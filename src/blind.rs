//! Blinds (Jalousie): what their states mean, and full travel that checks the
//! blind really moves. Shared by `loxli blind` and the MCP `blind` tool.
//!
//! A Jalousie's `/all` answer has `StatePos` (0 = up/open, 1 = down/closed),
//! `StateUp`/`StateDown` (1 while the motor runs that way) and `StateShade`
//! (slats, 0 = horizontal, 1 = vertical). See the structure file reference,
//! section Jalousie.
//!
//! `FullUp` and `FullDown` are not as simple as they look:
//! - Sent while the blind moves the other way, a full-travel command only stops
//!   it (seen live: `FullUp` during a `FullDown` left it at 35 %).
//! - Sent while it already moves that way, it may stop it too.
//! - Now and then the Miniserver answers 200 and the blind does not move.
//!
//! So [`full_travel`] reads the state first, stops a blind that moves the other
//! way before it sends the command, and checks for up to [`VERIFY_FOR`] that
//! the motor runs. If it does not, it sends the command once more.

use anyhow::Result;
use loxone_client::system::code_of;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

use crate::actions::{Action, BlindCmd};

/// How long to look for the motor to start after a full-travel command.
pub const VERIFY_FOR: Duration = Duration::from_millis(2000);
/// Time between two state reads while verifying.
pub const POLL_EVERY: Duration = Duration::from_millis(250);
/// Pause between stopping a blind and sending it the other way, so the
/// Miniserver sees two separate commands rather than a reversal.
pub const STOP_PAUSE: Duration = Duration::from_millis(500);
/// Pause before reading the state after a stop, position or slats command.
pub const SETTLE: Duration = Duration::from_millis(300);

/// A position this close to an end (0–1) counts as being there.
const END_TOLERANCE: f64 = 0.005;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Up => "up",
            Direction::Down => "down",
        }
    }

    fn opposite(self) -> Direction {
        match self {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        }
    }

    /// The Loxone full-travel command.
    pub fn command(self) -> &'static str {
        match self {
            Direction::Up => "FullUp",
            Direction::Down => "FullDown",
        }
    }
}

/// A blind's live state, as its `/all` answer gives it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BlindState {
    /// 0 = up/open, 1 = down/closed
    pub pos: Option<f64>,
    /// Slats: 0 = horizontal, 1 = vertical
    pub shade: Option<f64>,
    pub up: bool,
    pub down: bool,
    /// The safety shutdown is active (wind, …): the blind will not move
    pub safety: bool,
}

impl BlindState {
    /// From a Jalousie's `/all` answer. `None` when it has no blind states (a
    /// `CentralJalousie` reports only a value).
    pub fn from_all_xml(xml: &str) -> Option<BlindState> {
        let num =
            |k: &str| crate::util::xml_attr(xml, k).and_then(|v| v.trim().parse::<f64>().ok());
        Self::build(num)
    }

    /// From the `State*` attributes as `get_control` returns them.
    pub fn from_states(states: &BTreeMap<String, Value>) -> Option<BlindState> {
        let num = |k: &str| match states.get(k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        Self::build(num)
    }

    fn build(num: impl Fn(&str) -> Option<f64>) -> Option<BlindState> {
        let (pos, up, down) = (num("StatePos"), num("StateUp"), num("StateDown"));
        if pos.is_none() && up.is_none() && down.is_none() {
            return None;
        }
        Some(BlindState {
            pos,
            shade: num("StateShade"),
            up: up.is_some_and(|v| v != 0.0),
            down: down.is_some_and(|v| v != 0.0),
            safety: num("StateSafety").is_some_and(|v| v != 0.0),
        })
    }

    /// The way the motor runs now, if it runs.
    pub fn moving(&self) -> Option<Direction> {
        match (self.up, self.down) {
            (true, false) => Some(Direction::Up),
            (false, true) => Some(Direction::Down),
            _ => None,
        }
    }

    /// Standing at the end position of `dir` (fully up or fully down).
    pub fn at_end(&self, dir: Direction) -> bool {
        self.moving().is_none()
            && self.pos.is_some_and(|p| match dir {
                Direction::Up => p <= END_TOLERANCE,
                Direction::Down => p >= 1.0 - END_TOLERANCE,
            })
    }

    pub fn info(&self) -> BlindInfo {
        let pct = |v: f64| (v.clamp(0.0, 1.0) * 100.0).round() as u8;
        BlindInfo {
            position_percent: self.pos.map(pct),
            moving: self.moving().map(|d| d.as_str().to_string()),
            shade_position_percent: self.shade.map(pct),
        }
    }
}

/// A blind's state in plain terms, next to the raw `State*` values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
pub struct BlindInfo {
    /// Position in percent: 0 = fully up/open, 100 = fully down/closed. While
    /// the blind moves this is where it is now, not where it is going
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_percent: Option<u8>,
    /// "up" or "down" while the motor runs, null when the blind stands still
    pub moving: Option<String>,
    /// Slat angle in percent: 0 = horizontal (open), 100 = vertical (closed)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shade_position_percent: Option<u8>,
}

/// How full travel reads and drives one blind. The real one is [`ClientIo`];
/// tests drive the demo simulator.
pub trait BlindIo {
    /// The blind's state now (`None` when it reports none).
    fn read(&mut self) -> Result<Option<BlindState>>;
    /// Send one command; returns the Miniserver's answer.
    fn send(&mut self, cmd: &str) -> Result<Value>;
    fn sleep(&mut self, d: Duration);
}

/// [`BlindIo`] on a Miniserver: commands over HTTP, the state from `/all`.
pub struct ClientIo<'a> {
    pub lox: &'a loxone_client::client::LoxClient,
    pub uuid: &'a str,
}

impl BlindIo for ClientIo<'_> {
    fn read(&mut self) -> Result<Option<BlindState>> {
        Ok(BlindState::from_all_xml(&self.lox.get_all(self.uuid)?))
    }

    fn send(&mut self, cmd: &str) -> Result<Value> {
        Ok(self.lox.send_cmd(self.uuid, cmd)?)
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// A control type whose states [`BlindState`] reads: the types the blind
/// actions apply to.
pub fn is_blind_type(typ: &str) -> bool {
    Action::Blind(BlindCmd::Stop)
        .expected_types()
        .is_some_and(|t| t.contains(&typ))
}

/// What [`full_travel`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Travel {
    /// The commands sent, in order. Empty when the blind already moved that way.
    pub commands: Vec<String>,
    /// The answer to the last command sent (`Null` when none was sent). A code
    /// other than 200 ends the travel early; the caller reports it.
    pub last: Value,
    /// The command had to be sent a second time
    pub retried: bool,
    /// The blind moves that way, or stands at that end
    pub ok: bool,
    /// The last state read (`None` when the blind reports none)
    pub state: Option<BlindState>,
}

impl Travel {
    /// Why the blind did not move, for the user.
    pub fn failure(&self, name: &str, dir: Direction) -> String {
        let mut msg = format!(
            "'{}' did not start moving {} after {} was sent twice",
            name,
            dir.as_str(),
            dir.command()
        );
        if let Some(s) = &self.state {
            if let Some(p) = s.info().position_percent {
                msg.push_str(&format!("; it stands at {} %", p));
            }
            if s.safety {
                msg.push_str("; its safety shutdown (wind, frost, …) is active");
            }
        }
        msg.push_str(". Check it on site or in the Loxone app");
        msg
    }
}

fn is_ok(resp: &Value) -> bool {
    code_of(resp).is_none_or(|c| c == 200)
}

/// Drive a blind all the way up or down, and check that it moves.
///
/// 1. Read the state. Already moving that way: send nothing (another full
///    travel command could stop it).
/// 2. Moving the other way: stop it, wait [`STOP_PAUSE`], then send the
///    command. Loxone takes a full-travel command against the running
///    direction as a stop, so sending it alone would only stop the blind; a
///    stop followed by the command works whatever Loxone makes of the stop.
/// 3. Poll for [`VERIFY_FOR`] until the motor runs that way or the blind
///    stands at that end. If neither, do 1–3 once more (`retried`).
///
/// A blind without states (a `CentralJalousie`), or one whose state cannot be
/// read, just gets the command, as before this check existed.
pub fn full_travel(io: &mut impl BlindIo, dir: Direction) -> Result<Travel> {
    let mut t = Travel {
        commands: Vec::new(),
        last: Value::Null,
        retried: false,
        ok: false,
        state: io.read().ok().flatten(),
    };
    if t.state.is_none() {
        t.last = io.send(dir.command())?;
        t.commands.push(dir.command().to_string());
        t.ok = is_ok(&t.last);
        return Ok(t);
    }
    for attempt in 0..2 {
        t.retried = attempt > 0;
        let state = t.state.unwrap_or_default();
        if state.moving() == Some(dir) {
            t.ok = true;
            return Ok(t);
        }
        if state.moving() == Some(dir.opposite()) {
            for cmd in Action::Blind(BlindCmd::Stop).commands() {
                t.last = io.send(&cmd)?;
                t.commands.push(cmd);
                if !is_ok(&t.last) {
                    return Ok(t);
                }
            }
            io.sleep(STOP_PAUSE);
        }
        t.last = io.send(dir.command())?;
        t.commands.push(dir.command().to_string());
        if !is_ok(&t.last) {
            return Ok(t);
        }
        let mut waited = Duration::ZERO;
        while waited < VERIFY_FOR {
            io.sleep(POLL_EVERY);
            waited += POLL_EVERY;
            let Ok(state) = io.read() else {
                // cannot check: the command was taken (200), so say so
                t.state = None;
                t.ok = true;
                return Ok(t);
            };
            t.state = state;
            let s = t.state.unwrap_or_default();
            if s.moving() == Some(dir) || s.at_end(dir) {
                t.ok = true;
                return Ok(t);
            }
        }
    }
    Ok(t)
}

/// The state shortly after a stop, position or slats command, so the answer
/// says where the blind is and whether it moves.
pub fn settled_state(io: &mut impl BlindIo) -> Result<Option<BlindState>> {
    io.sleep(SETTLE);
    io.read()
}

/// Send an action to a control. An error unless the Miniserver took it and a
/// blind that is to travel does so.
#[cfg(feature = "web")]
pub fn send(
    lox: &loxone_client::client::LoxClient,
    uuid: &str,
    name: &str,
    action: &Action,
) -> Result<()> {
    let mut io = ClientIo { lox, uuid };
    let mut last = Value::Null;
    let mut stuck = None;
    if let Some(dir) = travel_direction(action) {
        let t = full_travel(&mut io, dir)?;
        if !t.ok {
            stuck = Some(t.failure(name, dir));
        }
        last = t.last;
    } else {
        for cmd in action.commands() {
            last = io.send(&cmd)?;
            if !is_ok(&last) {
                break;
            }
        }
    }
    if !is_ok(&last) {
        anyhow::bail!(
            "The Miniserver refused it (code {}).",
            code_of(&last).unwrap_or_default()
        );
    }
    match stuck {
        Some(why) => anyhow::bail!(why),
        None => Ok(()),
    }
}

/// The way a blind action travels all the way, if it does.
pub fn travel_direction(action: &Action) -> Option<Direction> {
    match action {
        Action::Blind(BlindCmd::Up) => Some(Direction::Up),
        Action::Blind(BlindCmd::Down) => Some(Direction::Down),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_all_answer() {
        let xml = r#"<LL control="dev/sps/io/x/all" value="0.355" Code="200" StatePos="0.355" StateUp="0" StateDown="1" StateShade="0.000" StateAutoShade="0" StateSafety="0"/>"#;
        let s = BlindState::from_all_xml(xml).unwrap();
        assert_eq!(s.moving(), Some(Direction::Down));
        assert!(!s.at_end(Direction::Down));
        let info = s.info();
        assert_eq!(info.position_percent, Some(36));
        assert_eq!(info.moving.as_deref(), Some("down"));
        assert_eq!(info.shade_position_percent, Some(0));
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({"position_percent": 36, "moving": "down", "shade_position_percent": 0})
        );
    }

    #[test]
    fn a_central_jalousie_has_no_blind_state() {
        let xml = r#"<LL control="dev/sps/io/x/all" value="2.0" Code="200"/>"#;
        assert_eq!(BlindState::from_all_xml(xml), None);
    }

    #[test]
    fn nearly_down_and_still_moving_is_not_down() {
        // seen live: a model read 0.012 + StateDown 1 as "all the way down"
        let mut states = BTreeMap::new();
        states.insert("StatePos".to_string(), json!(0.012));
        states.insert("StateDown".to_string(), json!(1));
        states.insert("StateUp".to_string(), json!(0));
        let s = BlindState::from_states(&states).unwrap();
        assert_eq!(s.info().position_percent, Some(1));
        assert_eq!(s.info().moving.as_deref(), Some("down"));
        assert!(!s.at_end(Direction::Down));
        assert!(
            !s.at_end(Direction::Up),
            "moving, so not standing at the top"
        );
        let still = BlindState {
            pos: Some(1.0),
            ..Default::default()
        };
        assert!(still.at_end(Direction::Down));
        assert_eq!(
            serde_json::to_value(still.info()).unwrap()["moving"],
            json!(null)
        );
    }

    /// A scripted blind for the cases the simulator does not cover.
    struct Scripted {
        reads: Vec<BlindState>,
        sent: Vec<String>,
        code: &'static str,
    }

    impl BlindIo for Scripted {
        fn read(&mut self) -> Result<Option<BlindState>> {
            let s = if self.reads.len() > 1 {
                self.reads.remove(0)
            } else {
                self.reads[0]
            };
            Ok(Some(s))
        }
        fn send(&mut self, cmd: &str) -> Result<Value> {
            self.sent.push(cmd.to_string());
            Ok(json!({"LL": {"Code": self.code}}))
        }
        fn sleep(&mut self, _: Duration) {}
    }

    /// Reads the state once, then fails.
    struct LosesState(bool);

    impl BlindIo for LosesState {
        fn read(&mut self) -> Result<Option<BlindState>> {
            if std::mem::replace(&mut self.0, true) {
                anyhow::bail!("timeout")
            }
            Ok(Some(BlindState::default()))
        }
        fn send(&mut self, _: &str) -> Result<Value> {
            Ok(json!({"LL": {"Code": "200"}}))
        }
        fn sleep(&mut self, _: Duration) {}
    }

    #[test]
    fn a_state_that_cannot_be_read_is_not_checked() {
        // before sending: just send
        let t = full_travel(&mut LosesState(true), Direction::Up).unwrap();
        assert!(t.ok && t.state.is_none());
        assert_eq!(t.commands, ["FullUp"]);
        // while checking: the command was taken, so it counts
        let t = full_travel(&mut LosesState(false), Direction::Up).unwrap();
        assert!(t.ok && !t.retried && t.state.is_none());
        assert_eq!(t.commands, ["FullUp"]);
    }

    #[test]
    fn direction_names_and_commands() {
        assert_eq!(Direction::Up.command(), "FullUp");
        assert_eq!(Direction::Down.as_str(), "down");
        assert_eq!(
            travel_direction(&crate::actions::parse_blind("close", None).unwrap()),
            Some(Direction::Down)
        );
        assert_eq!(travel_direction(&Action::Blind(BlindCmd::Stop)), None);
        assert!(is_blind_type("CentralJalousie"));
        assert!(!is_blind_type("Gate"));
    }

    #[test]
    fn a_refused_command_ends_the_travel() {
        let mut io = Scripted {
            reads: vec![BlindState::default()],
            sent: vec![],
            code: "403",
        };
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert_eq!(io.sent, ["FullDown"]);
        assert!(!t.ok);
        assert_eq!(code_of(&t.last), Some(403));
    }

    #[test]
    fn a_blind_in_safety_says_so() {
        let mut io = Scripted {
            reads: vec![BlindState {
                pos: Some(0.0),
                safety: true,
                ..Default::default()
            }],
            sent: vec![],
            code: "200",
        };
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert!(!t.ok);
        assert!(t.retried);
        assert_eq!(io.sent, ["FullDown", "FullDown"]);
        let msg = t.failure("Nord", Direction::Down);
        assert!(msg.contains("did not start moving down"), "{msg}");
        assert!(msg.contains("0 %"), "{msg}");
        assert!(msg.contains("safety"), "{msg}");
    }
}

/// Full travel against the demo house's simulator, which behaves like a real
/// Jalousie: a full-travel command against the running direction stops it.
#[cfg(all(test, feature = "tui"))]
mod sim_tests {
    use super::*;
    use crate::tui::demo::{Sim, structure};

    struct SimIo {
        sim: Sim,
        uuid: String,
        t: f64,
        /// Commands the "Miniserver" answers 200 but ignores
        drop: usize,
        sent: Vec<String>,
    }

    impl SimIo {
        fn new() -> SimIo {
            let sim = Sim::new(&structure());
            let uuid = sim.control_uuid("Office", "Blind").unwrap();
            SimIo {
                sim,
                uuid,
                t: 0.0,
                drop: 0,
                sent: Vec::new(),
            }
        }
        fn state(&self) -> BlindState {
            let v = |s: &str| self.sim.state_value(&self.uuid, s).unwrap_or(0.0);
            BlindState {
                pos: Some(v("position")),
                shade: Some(v("shadePosition")),
                up: v("up") != 0.0,
                down: v("down") != 0.0,
                safety: false,
            }
        }
        /// Let `secs` of simulated time pass.
        fn run(&mut self, secs: f64) {
            self.sleep(Duration::from_secs_f64(secs));
        }
    }

    impl BlindIo for SimIo {
        fn read(&mut self) -> Result<Option<BlindState>> {
            Ok(Some(self.state()))
        }
        fn send(&mut self, cmd: &str) -> Result<Value> {
            self.sent.push(cmd.to_string());
            if self.drop > 0 {
                self.drop -= 1;
                return Ok(serde_json::json!({"LL": {"Code": "200"}}));
            }
            self.sim
                .command(&self.uuid, cmd)
                .map_err(anyhow::Error::msg)
        }
        fn sleep(&mut self, d: Duration) {
            // small steps, like the TUI's clock
            let end = self.t + d.as_secs_f64();
            while self.t < end {
                self.t = (self.t + 0.1).min(end);
                self.sim.tick(self.t, 12.0);
            }
        }
    }

    #[test]
    fn the_simulator_stops_on_a_command_against_the_direction() {
        let mut io = SimIo::new();
        io.sim.command(&io.uuid, "FullDown").unwrap();
        io.run(1.0);
        assert_eq!(io.state().moving(), Some(Direction::Down));
        io.sim.command(&io.uuid, "FullUp").unwrap();
        let s = io.state();
        assert_eq!(s.moving(), None, "FullUp against the direction stops");
        let pos = s.pos.unwrap();
        io.run(2.0);
        assert_eq!(io.state().pos, Some(pos), "and it stays stopped");
    }

    #[test]
    fn the_simulator_stops_on_stop_and_ignores_off() {
        let mut io = SimIo::new();
        io.sim.command(&io.uuid, "FullDown").unwrap();
        io.run(0.5);
        io.sim.command(&io.uuid, "off").unwrap();
        io.run(0.5);
        assert_eq!(
            io.state().moving(),
            Some(Direction::Down),
            "off: still moving"
        );
        io.sim.command(&io.uuid, "stop").unwrap();
        assert_eq!(io.state().moving(), None);
    }

    #[test]
    fn down_from_still_sends_once_and_moves() {
        let mut io = SimIo::new();
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert!(t.ok && !t.retried);
        assert_eq!(t.commands, ["FullDown"]);
        assert_eq!(t.state.unwrap().moving(), Some(Direction::Down));
    }

    #[test]
    fn up_while_moving_down_stops_first_then_moves_up() {
        let mut io = SimIo::new();
        io.sim.command(&io.uuid, "FullDown").unwrap();
        io.run(1.0);
        let t = full_travel(&mut io, Direction::Up).unwrap();
        assert!(t.ok, "{t:?}");
        assert!(!t.retried);
        assert_eq!(t.commands, ["stop", "FullUp"]);
        assert_eq!(io.state().moving(), Some(Direction::Up));
    }

    #[test]
    fn already_moving_that_way_sends_nothing() {
        let mut io = SimIo::new();
        io.sim.command(&io.uuid, "FullDown").unwrap();
        io.run(0.5);
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert!(t.ok);
        assert!(t.commands.is_empty());
        assert!(io.sent.is_empty());
        assert_eq!(io.state().moving(), Some(Direction::Down));
    }

    #[test]
    fn an_ignored_command_is_sent_again() {
        let mut io = SimIo::new();
        io.drop = 1;
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert!(t.ok && t.retried, "{t:?}");
        assert_eq!(t.commands, ["FullDown", "FullDown"]);
        assert_eq!(io.state().moving(), Some(Direction::Down));
    }

    #[test]
    fn a_blind_that_never_moves_is_not_ok() {
        let mut io = SimIo::new();
        io.drop = usize::MAX;
        let t = full_travel(&mut io, Direction::Down).unwrap();
        assert!(!t.ok && t.retried);
        assert_eq!(t.commands, ["FullDown", "FullDown"]);
        assert!(t.failure("Blind", Direction::Down).contains("60 %"));
    }

    #[test]
    fn a_blind_at_the_end_is_ok_without_moving() {
        let mut io = SimIo::new();
        full_travel(&mut io, Direction::Up).unwrap();
        io.run(30.0);
        assert!(io.state().at_end(Direction::Up));
        io.sent.clear();
        let t = full_travel(&mut io, Direction::Up).unwrap();
        assert!(t.ok && !t.retried, "{t:?}");
        assert_eq!(t.commands, ["FullUp"]);
    }
}
