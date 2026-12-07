//! Lox Logic abstract syntax and canonical text emission.

pub use crate::access::PrincipalKind;
use crate::connectors::{PortUnit, central_member_type, port_unit};
use crate::error::{Error, Result};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

mod check;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Module {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Extern(ExternDecl),
    Block(BlockDecl),
    Wire(WireDecl),
    Set(SetDecl),
    /// `target.title|room|category = value` — claim one attribute of an
    /// extern object.
    Attr(AttrDecl),
    Let(LetDecl),
    Removed(RemovedDecl),
    Moved(MovedDecl),
    /// `template <name>(<params>)` … `end` — a reusable statement body.
    /// Declares nothing by itself; each instantiation expands it.
    Template(TemplateDecl),
    /// `<slug> = <template_name>(<param>: <arg>, …)` — a template
    /// instantiation, distinguished from a block declaration by the
    /// lowercase callee. Shares [`BlockDecl`]'s shape (`block_type`
    /// holds the template name; a label string is not allowed).
    Instance(BlockDecl),
    /// `defaults <Type>(Port: value, …)` — parameter values for every
    /// managed block of `<Type>` that does not bind the port itself.
    /// Top level only, one per type; [`Module::expand`] applies it and
    /// drops it.
    Defaults(DefaultsDecl),
    /// `target.Port <- <expr>` — expression sugar: the boolean
    /// expression desugars into managed gate/comparator blocks whose
    /// result is wired onto the extern port. A bare `slug.Port` RHS is a
    /// plain [`Item::Wire`], not an expression.
    ExprWire(ExprWireDecl),
    /// `<slug> = <expr>`, a named signal. It desugars like an inline
    /// expression, but its top block is `<slug>` (hand-owned in the
    /// lockfile). Its sub-blocks are `<slug>__<op><n>` (expression-owned).
    Signal(SignalDecl),
    /// `page "Title"` — the base-config page the following block
    /// declarations are placed on. Positional: governs every block
    /// after it, until the next `page` statement or the end of its
    /// fragment ([`Item::FragmentEnd`]); blocks above a fragment's first
    /// `page` statement keep the compile options' default page.
    Page(PageDecl),
    /// The end of one file of a directory module, inserted between the
    /// fragments by [`Module::from_fragments`]. Never parsed or printed:
    /// it only ends the governance of the fragment's last `page`.
    FragmentEnd,
    /// A blank line below a whole-line comment. `fmt` keeps it, so a comment
    /// written apart from the next statement stays apart, and one written
    /// right above it stays attached. Means nothing to the compile.
    Gap,
    /// `test "Name"` … `end` — a simulator-backed scenario.
    /// `compile` ignores it entirely; `loxl test` compiles the module in
    /// memory and replays the body in the simulator.
    Test(TestDecl),
    /// `tiles <name>` … `end` — a named set of Touch Pure Flex tile
    /// programs.
    Tiles(TilesDecl),
    /// `<device>.tiles = <name>` — write a tiles set onto an extern Touch
    /// Pure Flex.
    TilesClaim(TilesClaim),
    /// `access <name>` … `end` — a named set of access rights (who may
    /// open an NFC Code Touch, and when); `recipients <name>` … `end` — a
    /// named set of push notification recipients.
    Access(AccessDecl),
    /// `<code_touch>.access = <name>` or `<notification>.recipients =
    /// <name>` — write an access or recipients set onto its block.
    AccessClaim(AccessClaim),
    /// `schedule <name>` … `end` — a named DayTimer schedule.
    Schedule(ScheduleDecl),
    /// `<timer>.schedule = <name>` — write a schedule onto a DayTimer,
    /// extern or managed.
    ScheduleClaim(ScheduleClaim),
    /// `moods <name>` … `end` — a named set of LightController2 moods.
    Moods(MoodsDecl),
    /// `<controller>.moods = <name>` — write a mood set onto a
    /// LightController2, extern or managed.
    MoodsClaim(MoodsClaim),
    /// `<central>.members = (a, b, …)` — the blocks a CentralLight or
    /// CentralShade commands, in order.
    MembersClaim(MembersClaim),
    /// `rule <slug>` … `end` — what an extern Automatic Designer rule does:
    /// active or not, its conditions and its actions.
    Rule(RuleDecl),
    /// What a hardware declaration owns, after [`Module::expand`]: the
    /// declaration became an extern of its object and this. Never parsed
    /// or printed.
    Owned(OwnedDecl),
    /// A whole-line `#` comment, stored verbatim (text after the `#`) so
    /// formatting is non-destructive. Statements carry their own trailing
    /// comments; argument lists carry theirs as [`ArgItem`]s.
    Comment(String),
}

/// A parameter/assignment value. The variant records how the value was
/// written, so canonical emission never has to guess from the content — a
/// quoted string stays quoted even when it happens to contain digits and
/// signs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Bare numeric literal, kept exactly as written (e.g. `-2.5`).
    /// Always matches `-?[0-9]+(\.[0-9]+)?`.
    Number(String),
    /// Quoted string, stored decoded. (A quoted string that reads as a
    /// number is canonicalized to [`Value::Number`] at parse time, so each
    /// value has exactly one canonical spelling.)
    Str(String),
    /// Bare identifier referencing a `let` constant.
    Ref(String),
    /// A number with a unit suffix (`40s`, `1.5h`, `2700K`), kept as
    /// written; the compiler resolves it to the port's base unit
    /// (`1.5h` → `5400`) when emitting `Def=`.
    Unit { number: String, unit: Unit },
    /// `file("hue.c")` — text read from a file next to the declaring
    /// `.loxl` file; binds only program text (`Code:` on Code16).
    /// `path` is kept as written; `text` is filled by
    /// [`Module::load_files`] (CRLF normalized to LF) and stays `None`
    /// for a module parsed from a string alone.
    File { path: String, text: Option<String> },
    /// A time of day, `HH:MM` or `HH:MM:SS`, kept as written (two-digit
    /// minutes and seconds, hours 0–23); it resolves to seconds since
    /// midnight (`19:00` → `68400`). Binds only time-of-day parameters
    /// (`connectors::clock_params`, `At:` on PulseAt).
    Clock(String),
    /// `on` / `off` — a digital value (v2). Compiles to what the port
    /// stores: `1`/`0` on a connector or numeric attribute, `true`/`false`
    /// on a text-boolean attribute (`connectors::bool_params`, e.g.
    /// `Analog:` on VirtualIn).
    Bool(bool),
    /// A calendar date, `YYYY-MM-DD` or a day of the year `MM-DD`, kept
    /// as written (two-digit month and day). Binds only a calendar
    /// entry's `on:`, `from:` and `to:`.
    Date(String),
    /// `let aussen = sensor.AQ` — an alias of a port. It names the port
    /// wherever a port may stand and is never a value.
    Port(PortRef),
}

/// Seconds since midnight of a `HH:MM[:SS]` time of day, `None` unless
/// it is one (00:00 … 23:59:59, minutes and seconds two digits).
pub fn clock_seconds(s: &str) -> Option<u32> {
    let mut parts = s.split(':');
    let (h, m, sec) = (parts.next()?, parts.next()?, parts.next());
    if parts.next().is_some() || h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) || sec.is_some_and(|x| x.len() != 2 || !digits(x)) {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    let sec: u32 = sec.map_or(Some(0), |x| x.parse().ok())?;
    (h < 24 && m < 60 && sec < 60).then_some(h * 3600 + m * 60 + sec)
}

/// The canonical spelling of seconds since midnight: `HH:MM`, or
/// `HH:MM:SS` when the seconds are not zero. `None` beyond a day.
pub fn clock_text(seconds: u32) -> Option<String> {
    if seconds >= 86_400 {
        return None;
    }
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    Some(if s == 0 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    })
}

/// A value's unit suffix. Time units scale to Loxone's base unit,
/// seconds; `K` (color temperature), `%` and `°` are annotations with
/// factor 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Ms,
    S,
    Min,
    H,
    K,
    Pct,
    Deg,
}

impl Unit {
    /// `ms`, `s`, `min` or `h`.
    pub fn is_time(self) -> bool {
        matches!(self, Unit::Ms | Unit::S | Unit::Min | Unit::H)
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Ms => "ms",
            Unit::S => "s",
            Unit::Min => "min",
            Unit::H => "h",
            Unit::K => "K",
            Unit::Pct => "%",
            Unit::Deg => "°",
        }
    }

    pub fn parse(s: &str) -> Option<Unit> {
        Some(match s {
            "ms" => Unit::Ms,
            "s" => Unit::S,
            "min" => Unit::Min,
            "h" => Unit::H,
            "K" => Unit::K,
            "%" => Unit::Pct,
            "°" => Unit::Deg,
            _ => return None,
        })
    }

    /// `(multiplier, extra decimal digits)`: the literal scales by
    /// `multiplier / 10^shift` into the base unit.
    fn factor(self) -> (u128, u32) {
        match self {
            Unit::Ms => (1, 3),
            Unit::S | Unit::K | Unit::Pct | Unit::Deg => (1, 0),
            Unit::Min => (60, 0),
            Unit::H => (3600, 0),
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.suffix())
    }
}

/// The duration `raw` (a `Def=` value) of a port documented in milliseconds, seconds or
/// minutes, spelled with the largest time suffix that writes it as a whole
/// number (`300` s → `5min`, `0.3` s → `300ms`, `7200` s → `2h`). `None`
/// for a port of any other unit or none documented, for zero, and where no
/// suffix reproduces `raw` exactly: the value then stays a plain number.
pub(crate) fn duration_value(block_type: &str, port: &str, raw: &str) -> Option<Value> {
    let pu = port_unit(block_type, port)?;
    let per_ms: u128 = match pu {
        PortUnit::Milliseconds => 1,
        PortUnit::Seconds => 1000,
        PortUnit::Minutes => 60_000,
        _ => return None,
    };
    if !is_number_literal(raw) {
        return None;
    }
    let (neg, rest) = match raw.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, raw),
    };
    let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let mantissa: u128 = format!("{int}{frac}").parse().ok()?;
    let scaled = mantissa.checked_mul(per_ms)?;
    let den = 10u128.checked_pow(frac.len() as u32)?;
    if scaled == 0 || scaled % den != 0 {
        return None;
    }
    let ms = scaled / den;
    for (unit, size) in [
        (Unit::H, 3_600_000u128),
        (Unit::Min, 60_000),
        (Unit::S, 1000),
        (Unit::Ms, 1),
    ] {
        if ms % size != 0 {
            continue;
        }
        let number = format!("{}{}", if neg { "-" } else { "" }, ms / size);
        // Exactly the bytes the compile writes back, or no suffix.
        if scale_for_port(&number, unit, Some(pu)).as_deref() == Ok(raw) {
            return Some(Value::Unit { number, unit });
        }
    }
    None
}

/// Resolve a suffixed value for a port whose documented unit is
/// `port_unit`: time suffixes scale into the port's own time unit
/// (seconds or minutes), `%`, `K` and `°` bind only where they mean what
/// the port is in. `None` (undocumented port) keeps the default reading:
/// time in seconds, `%`, `K` and `°` as annotations. The error is the
/// reason, without the port's name (callers add it).
pub(crate) fn scale_for_port(
    number: &str,
    unit: Unit,
    port_unit: Option<PortUnit>,
) -> std::result::Result<String, String> {
    let overflow = || format!("`{number}{unit}` overflows its unit");
    let is_time = matches!(unit, Unit::Ms | Unit::S | Unit::Min | Unit::H);
    let mismatch = |pu: PortUnit| {
        Err(format!(
            "`{number}{unit}` does not fit. The port is documented in {}",
            pu.describe()
        ))
    };
    match port_unit {
        None => scale_by_unit(number, unit).ok_or_else(overflow),
        Some(PortUnit::Seconds) if is_time => scale_by_unit(number, unit).ok_or_else(overflow),
        Some(PortUnit::Milliseconds) if is_time => scale_by_unit(number, unit)
            .and_then(|seconds| scale_decimal(&seconds, 1000, 0))
            .ok_or_else(overflow),
        Some(PortUnit::Minutes) if is_time => {
            let seconds = scale_by_unit(number, unit).ok_or_else(overflow)?;
            divide_exact(&seconds, 60).ok_or_else(|| {
                format!(
                    "`{number}{unit}` is not an exact number of minutes, which the port takes. \
                     Write it in `min`"
                )
            })
        }
        Some(PortUnit::Percent) if unit == Unit::Pct => Ok(number.to_string()),
        Some(PortUnit::Kelvin) if unit == Unit::K => Ok(number.to_string()),
        Some(PortUnit::Degrees) if unit == Unit::Deg => Ok(number.to_string()),
        Some(pu) => mismatch(pu),
    }
}

/// `decimal / divisor` as an exact decimal literal, or `None` when the
/// quotient does not terminate (`10 / 60`).
fn divide_exact(decimal: &str, divisor: u128) -> Option<String> {
    let (neg, rest) = match decimal.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, decimal),
    };
    let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let mut num: u128 = format!("{int}{frac}").parse().ok()?;
    let mut den = divisor.checked_mul(10u128.checked_pow(frac.len() as u32)?)?;
    let g = gcd(num, den);
    num /= g;
    den /= g;
    // Terminating iff the reduced denominator is 2^a·5^b; then
    // num/den = num·(10^k/den) / 10^k with k = max(a, b).
    let (mut twos, mut fives, mut rest) = (0u32, 0u32, den);
    while rest % 2 == 0 {
        rest /= 2;
        twos += 1;
    }
    while rest % 5 == 0 {
        rest /= 5;
        fives += 1;
    }
    if rest != 1 {
        return None;
    }
    let point = twos.max(fives);
    let num = num.checked_mul(10u128.checked_pow(point)? / den)?;
    let digits = num.to_string();
    let point = point as usize;
    let mut out = if point == 0 {
        digits
    } else {
        let (i, f) = if digits.len() > point {
            let split = digits.len() - point;
            (digits[..split].to_string(), digits[split..].to_string())
        } else {
            ("0".to_string(), format!("{digits:0>point$}"))
        };
        let f = f.trim_end_matches('0');
        if f.is_empty() { i } else { format!("{i}.{f}") }
    };
    if neg && out != "0" {
        out.insert(0, '-');
    }
    Some(out)
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// Scale a number literal (`-?digits(.digits)?`) by a unit's factor,
/// exactly, rendering a plain number literal (`1.5`×3600 → `5400`,
/// `250`÷1000 → `0.25`). `None` when the digits overflow the exact range.
pub(crate) fn scale_by_unit(number: &str, unit: Unit) -> Option<String> {
    let (mul, shift) = unit.factor();
    scale_decimal(number, mul, shift)
}

/// `number · mul / 10^shift` as an exact decimal literal.
fn scale_decimal(number: &str, mul: u128, shift: u32) -> Option<String> {
    let (neg, rest) = match number.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, number),
    };
    let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let mantissa: u128 = format!("{int}{frac}").parse().ok()?;
    let mantissa = mantissa.checked_mul(mul)?;
    let point = frac.len() as u32 + shift;
    let digits = mantissa.to_string();
    let mut out = if point == 0 {
        digits
    } else {
        let point = point as usize;
        let (int, frac) = if digits.len() > point {
            let split = digits.len() - point;
            (digits[..split].to_string(), digits[split..].to_string())
        } else {
            ("0".to_string(), format!("{digits:0>point$}"))
        };
        let frac = frac.trim_end_matches('0');
        if frac.is_empty() {
            int
        } else {
            format!("{int}.{frac}")
        }
    };
    if neg && out != "0" {
        out.insert(0, '-');
    }
    Some(out)
}

impl Value {
    /// Classify a raw literal (e.g. a `Def=` value lifted from XML).
    pub fn from_literal(s: &str) -> Value {
        if is_number_literal(s) {
            Value::Number(s.to_string())
        } else {
            Value::Str(s.to_string())
        }
    }

    /// The literal content this value resolves to: `Number`/`Str` verbatim,
    /// `Unit` scaled into its base unit, `File` its loaded text, `Clock`
    /// its seconds since midnight, `Bool` `1`/`0`; `None` for
    /// a `Ref` (resolve it through [`Module::resolve_value`]) and for a
    /// `File` that was never loaded.
    pub fn literal(&self) -> Option<Cow<'_, str>> {
        match self {
            Value::Number(s) | Value::Str(s) => Some(Cow::Borrowed(s)),
            Value::Ref(_) => None,
            Value::Unit { number, unit } => scale_by_unit(number, *unit).map(Cow::Owned),
            Value::File { text, .. } => text.as_deref().map(Cow::Borrowed),
            Value::Clock(t) => clock_seconds(t).map(|s| Cow::Owned(s.to_string())),
            Value::Bool(b) => Some(Cow::Borrowed(if *b { "1" } else { "0" })),
            Value::Date(d) => Some(Cow::Borrowed(d)),
            Value::Port(_) => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Number(n) => f.write_str(n),
            Value::Str(s) => f.write_str(&quote(s)),
            Value::Ref(r) => f.write_str(r),
            Value::Unit { number, unit } => write!(f, "{number}{unit}"),
            Value::File { path, .. } => write!(f, "file({})", quote(path)),
            Value::Clock(t) => f.write_str(t),
            Value::Bool(b) => f.write_str(if *b { "on" } else { "off" }),
            Value::Date(d) => f.write_str(d),
            Value::Port(p) => write!(f, "{p}"),
        }
    }
}

/// Whether `s` is exactly a number token: `-?[0-9]+(\.[0-9]+)?`.
pub(crate) fn is_number_literal(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    digits(int) && frac.is_none_or(digits)
}

/// `extern slug = Type(matcher: "value")` — a reference to an object owned
/// by Loxone Config (hardware, system blocks, anything unmanaged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternDecl {
    pub slug: String,
    pub block_type: String,
    pub match_spec: MatchSpec,
    /// Room constraint (`room: "Büro"`): the object's `<IoData Pr=…>`
    /// must point at a `Place` with this title. Narrows `iname`/`title`
    /// matching where titles repeat per room; never combined with
    /// `uuid` (which pins exactly).
    pub room: Option<String>,
    /// Category constraint (`category: "Beleuchtung"`): the object's
    /// `<IoData Cr=…>` must point at a `Category` with this title.
    pub category: Option<String>,
    /// Device constraint (`device: "B0123456"`): the serial number of
    /// the hardware the object belongs to — the `Serial=` of its nearest
    /// enclosing Tree device, extension or Miniserver. Narrows
    /// `iname`/`title` matching where identical devices repeat their I/O
    /// titles; unlike a room or a title, it does not change in the GUI.
    pub device: Option<String>,
    /// Port bindings in the declaration (`AutoShade: beschatten`,
    /// `TargetPos: 70`): the wires and assignments onto the extern's
    /// ports, which [`Module::lowered`] turns into statements.
    pub args: Vec<ArgItem>,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
    /// The comment on the closing `)` line of a multi-line declaration.
    pub close_comment: Option<String>,
}

impl ExternDecl {
    /// The matchers as argument bindings, for the formatter.
    fn matcher_args(&self) -> Vec<ArgItem> {
        let str_arg = |k: &str, v: &str| {
            ArgItem::Binding(Binding {
                port: k.to_string(),
                kind: BindingKind::Param(Value::Str(v.to_string())),
                comment: None,
            })
        };
        let ref_arg = |k: &str, v: &str| {
            ArgItem::Binding(Binding {
                port: k.to_string(),
                kind: BindingKind::Param(Value::Ref(v.to_string())),
                comment: None,
            })
        };
        let mut out = match &self.match_spec {
            MatchSpec::Uuid(v) => vec![str_arg("uuid", v)],
            MatchSpec::IName(v) => vec![str_arg("iname", v)],
            MatchSpec::Title(v) => vec![str_arg("title", v)],
            MatchSpec::Mirrors(v) => vec![ref_arg("mirrors", v)],
            MatchSpec::Serial(v) => vec![str_arg("serial", v)],
            MatchSpec::Create { kind, tree, branch } => {
                let mut v = vec![str_arg("kind", kind), ref_arg("tree", tree)];
                if let Some(b) = branch {
                    v.push(str_arg("branch", b));
                }
                v
            }
            MatchSpec::Within { device, iname } => {
                vec![ref_arg("device", device), str_arg("iname", iname)]
            }
            MatchSpec::Plugin { gid } => vec![str_arg("gid", gid)],
        };
        if let Some(r) = &self.room {
            out.push(str_arg("room", r));
        }
        if let Some(c) = &self.category {
            out.push(str_arg("category", c));
        }
        if let Some(d) = &self.device {
            out.push(str_arg("device", d));
        }
        out
    }

    /// The port bindings of the declaration.
    pub fn bindings(&self) -> impl Iterator<Item = &Binding> {
        self.args.iter().filter_map(|a| match a {
            ArgItem::Binding(b) => Some(b),
            _ => None,
        })
    }

    /// The full match spec as source text: `title: "…", room: "…"`.
    pub fn spec(&self) -> String {
        let mut s = self.match_spec.to_string();
        if let Some(r) = &self.room {
            s.push_str(&format!(", room: {}", quote(r)));
        }
        if let Some(c) = &self.category {
            s.push_str(&format!(", category: {}", quote(c)));
        }
        if let Some(d) = &self.device {
            s.push_str(&format!(", device: {}", quote(d)));
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchSpec {
    Uuid(String),
    IName(String),
    Title(String),
    /// `mirrors: <slug>` — for `InputRef`/`OutputRef` externs only:
    /// matches the ref object whose `Ref=` attribute names the object the
    /// given slug resolves to (a managed block, or another extern of the
    /// module). Where a page holds several refs of the same target, the
    /// declaring file's `page` statement narrows the candidates; a still
    /// ambiguous match is refused (keep `uuid:` for those).
    Mirrors(String),
    /// `serial: "B0A1B2C3"` — a hardware device by its own serial: the
    /// `Serial=` of a Tree device or an extension, the MAC an Air device's
    /// `IP=` encodes. Compared without case and `:`.
    Serial(String),
    /// A Tree device the compiler creates: `kind:` names its type, `tree:`
    /// the declaration of the Tree extension it goes on, `branch:` the
    /// branch. The lockfile keeps the UUID it was given.
    Create {
        kind: String,
        tree: String,
        branch: Option<String>,
    },
    /// An input or output of a created device, by its designation:
    /// `device:` names the device's declaration.
    Within {
        device: String,
        iname: String,
    },
    /// A Network Periphery plugin the compiler creates: `gid:` names its
    /// package. The lockfile keeps the UUID it was given.
    Plugin {
        gid: String,
    },
}

impl MatchSpec {
    /// The lockfile's `matched_by` name of the matcher.
    pub fn kind(&self) -> &'static str {
        match self {
            MatchSpec::Uuid(_) => "uuid",
            MatchSpec::IName(_) | MatchSpec::Within { .. } => "iname",
            MatchSpec::Title(_) => "title",
            MatchSpec::Mirrors(_) => "mirrors",
            MatchSpec::Serial(_) => "serial",
            MatchSpec::Create { .. } | MatchSpec::Plugin { .. } => "created",
        }
    }
}

impl fmt::Display for MatchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MatchSpec::Uuid(v) => write!(f, "uuid: {}", quote(v)),
            MatchSpec::IName(v) => write!(f, "iname: {}", quote(v)),
            MatchSpec::Title(v) => write!(f, "title: {}", quote(v)),
            MatchSpec::Mirrors(v) => write!(f, "mirrors: {v}"),
            MatchSpec::Serial(v) => write!(f, "serial: {}", quote(v)),
            MatchSpec::Create { kind, tree, branch } => {
                write!(f, "kind: {}, tree: {tree}", quote(kind))?;
                match branch {
                    Some(b) => write!(f, ", branch: {}", quote(b)),
                    None => Ok(()),
                }
            }
            MatchSpec::Within { device, iname } => {
                write!(f, "device: {device}, iname: {}", quote(iname))
            }
            MatchSpec::Plugin { gid } => write!(f, "gid: {}", quote(gid)),
        }
    }
}

/// `slug = Type("Label", Port: value, Port: source.Q, …)` — a managed block
/// the compiler owns end-to-end. The argument list declares the block's
/// entire input situation in one place: a literal (or constant) binds the
/// port's `Def=` parameter, a `slug.Port` reference wires that source into
/// the port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDecl {
    pub slug: String,
    pub block_type: String,
    /// The optional leading string argument: the display title
    /// (defaults to the slug).
    pub title: Option<String>,
    /// Keyword arguments and whole-line comments, in source order.
    pub args: Vec<ArgItem>,
    /// Trailing `#` comment on the header line (after the `(` when the
    /// call spans lines).
    pub comment: Option<String>,
    /// Trailing `#` comment on the closing `)` line, verbatim.
    pub close_comment: Option<String>,
}

impl BlockDecl {
    /// All keyword arguments, in source order.
    pub fn bindings(&self) -> impl Iterator<Item = &Binding> {
        self.args.iter().filter_map(|a| match a {
            ArgItem::Binding(b) => Some(b),
            ArgItem::Comment(_) => None,
        })
    }

    /// The parameter bindings (`Port: value`), emitted as `Def=` on the
    /// corresponding connectors.
    pub fn params(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.bindings().filter_map(|b| match &b.kind {
            BindingKind::Param(v) => Some((b.port.as_str(), v)),
            _ => None,
        })
    }

    /// The wire bindings (`Port: source.Q`) as `(sink_port, source)`.
    pub fn input_wires(&self) -> impl Iterator<Item = (&str, &PortRef)> {
        self.bindings().filter_map(|b| match &b.kind {
            BindingKind::Wire(src) => Some((b.port.as_str(), src)),
            _ => None,
        })
    }

    /// The expression bindings (`Port: a.Q and b.Q`) as `(sink_port, expr)`
    /// — desugared by [`Module::desugar`] like `<-` expressions.
    pub fn expr_bindings(&self) -> impl Iterator<Item = (&str, &Expr)> {
        self.bindings().filter_map(|b| match &b.kind {
            BindingKind::Expr(e) => Some((b.port.as_str(), e)),
            _ => None,
        })
    }
}

/// The attributes a hardware declaration owns (`x = TreeSensor("Klingel",
/// device: taster, iname: "I0", Desc: "…")`): written on every compile,
/// with no original kept, so the statement's removal leaves them as they
/// are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedDecl {
    pub slug: String,
    pub block_type: String,
    /// The slug of the device an I/O belongs to.
    pub device: Option<String>,
    /// The label: the object's `Title=`.
    pub title: Option<String>,
    pub room: Option<Value>,
    pub category: Option<Value>,
    /// Settings (`Desc`, `Unit`, `MinTime`, `StatsType`, …), in source order.
    pub settings: Vec<(String, Value)>,
}

/// `defaults <Type>(Port: value, …)` — the parameter values every
/// managed block of `block_type` takes for the ports it does not bind
/// itself (template bodies included). Values only: no label, no wires,
/// no expressions, no identity bindings (`device:`, `mirrors:`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultsDecl {
    pub block_type: String,
    /// `Port: value` bindings (always [`BindingKind::Param`]) and
    /// whole-line comments, in source order.
    pub args: Vec<ArgItem>,
    /// Trailing `#` comment on the header line.
    pub comment: Option<String>,
    /// Trailing `#` comment on the closing `)` line.
    pub close_comment: Option<String>,
}

impl DefaultsDecl {
    /// The `(port, value)` pairs, in source order.
    pub fn params(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.args.iter().filter_map(|a| match a {
            ArgItem::Binding(Binding {
                port,
                kind: BindingKind::Param(v),
                ..
            }) => Some((port.as_str(), v)),
            _ => None,
        })
    }
}

/// One entry of a block's argument list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgItem {
    Binding(Binding),
    /// A whole-line `#` comment inside the argument list, verbatim.
    Comment(String),
}

/// `Port: value` (parameter), `Port: slug.Port` (wire), or
/// `Port: <expr>` (expression sugar) inside a block's argument list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub port: String,
    pub kind: BindingKind,
    /// Trailing `#` comment on the argument line, verbatim.
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingKind {
    /// A literal or constant reference: becomes `Def=` on the port.
    Param(Value),
    /// A `slug.Port` source reference: becomes a wire into the port.
    Wire(PortRef),
    /// A boolean expression: desugars into gate/comparator blocks
    /// whose result is wired into the port — the same machinery as the
    /// `<-` expression statement. A bare `slug.Port` stays a
    /// [`BindingKind::Wire`], a bare value a [`BindingKind::Param`].
    Expr(Expr),
}

impl fmt::Display for BindingKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindingKind::Param(v) => v.fmt(f),
            BindingKind::Wire(r) => r.fmt(f),
            BindingKind::Expr(e) => e.fmt(f),
        }
    }
}

/// `target.Port <- source.Port` — a wire onto an *extern* port (wires into
/// managed blocks are written in the block's argument list). Recorded in
/// the lockfile so removing the statement removes the wire again without
/// touching wires drawn in Loxone Config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireDecl {
    pub to: PortRef,
    pub from: PortRef,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `target.Port <- <expr>` — expression sugar on an extern port.
/// [`Module::desugar`] turns the expression into managed gate/comparator
/// blocks (synthetic slugs `<target>_<port>__<op><n>`, locked like
/// hand-written blocks but marked expression-owned) plus a plain wire from
/// the root block's `Q` onto the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprWireDecl {
    pub to: PortRef,
    pub expr: Expr,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `<slug> = <expr>`, a named signal. [`Module::desugar`] turns the
/// expression into the blocks an inline expression gets, but the top block
/// takes the slug itself. Its output is `<slug>.Q` for a gate or
/// comparator and `<slug>.AQ` for the `Formula` of an arithmetic signal.
///
/// The sub-blocks are `<slug>__<op><n>` and expression-owned. The top block
/// is hand-owned: a deleted signal needs `removed <slug>`, a renamed one
/// `moved`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalDecl {
    pub slug: String,
    /// Never a bare port or value — the parser refuses those (an alias is
    /// not a block).
    pub expr: Expr,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// A boolean expression on the RHS of `<-`. Precedence, loosest to
/// tightest: `or` < `and` < `not` < comparison < `+ -` < `* /`.
/// Comparisons do not chain. Arithmetic stands alone (a whole `<-` RHS or
/// a whole argument binding) — mixing it under gates or comparisons is
/// deferred, with parse-time errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Or(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cmp {
        op: CmpOp,
        lhs: Operand,
        rhs: Operand,
    },
    /// Arithmetic. Children are always `Atom` or
    /// `Arith` (the parser rejects boolean subtrees); each maximal tree
    /// desugars to ONE `Formula` block.
    Arith {
        op: ArithOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// A bare operand in gate position — a boolean source port. Constants
    /// here are rejected at desugar time (they cannot drive a gate input).
    Atom(Operand),
}

/// Comparison operator; each maps to one verified comparator block type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
    Ne,
}

impl CmpOp {
    pub fn symbol(self) -> &'static str {
        match self {
            CmpOp::Ge => ">=",
            CmpOp::Gt => ">",
            CmpOp::Le => "<=",
            CmpOp::Lt => "<",
            CmpOp::Eq => "==",
            CmpOp::Ne => "!=",
        }
    }
}

/// Arithmetic operator; all four land in the same `Formula` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
}

impl ArithOp {
    pub fn symbol(self) -> &'static str {
        match self {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "/",
        }
    }
}

/// A leaf of an expression: a source port or a constant (number or `let`
/// reference).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand {
    Port(PortRef),
    Value(Value),
    /// Arithmetic on one side of a comparison (`x.AQ + 1 >= 5`): the
    /// whole comparison then desugars into one `Formula` block, which
    /// evaluates the comparison itself. Always an [`Expr::Arith`].
    Arith(Box<Expr>),
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operand::Port(p) => p.fmt(f),
            Operand::Value(v) => v.fmt(f),
            Operand::Arith(e) => e.fmt(f),
        }
    }
}

impl Operand {
    /// Whether the operand is arithmetic.
    pub fn is_arith(&self) -> bool {
        matches!(self, Operand::Arith(_))
    }
}

impl Expr {
    /// Every leaf operand, in evaluation (post-order) order.
    pub fn operands(&self) -> Vec<&Operand> {
        let mut out = Vec::new();
        self.collect_operands(&mut out);
        out
    }

    fn collect_operands<'a>(&'a self, out: &mut Vec<&'a Operand>) {
        match self {
            Expr::Or(a, b) | Expr::And(a, b) => {
                a.collect_operands(out);
                b.collect_operands(out);
            }
            Expr::Not(x) => x.collect_operands(out),
            Expr::Cmp { lhs, rhs, .. } => {
                for o in [lhs, rhs] {
                    match o {
                        Operand::Arith(e) => e.collect_operands(out),
                        leaf => out.push(leaf),
                    }
                }
            }
            Expr::Arith { lhs, rhs, .. } => {
                lhs.collect_operands(out);
                rhs.collect_operands(out);
            }
            Expr::Atom(o) => out.push(o),
        }
    }

    /// Whether a comparison compares arithmetic, or arithmetic stands
    /// where a gate reads a signal: the node is one `Formula` block then.
    pub fn is_formula(&self) -> bool {
        match self {
            Expr::Arith { .. } => true,
            Expr::Cmp { lhs, rhs, .. } => lhs.is_arith() || rhs.is_arith(),
            _ => false,
        }
    }

    /// Binding strength for canonical (minimal-paren) emission.
    /// The pieces of the top-level `and`/`or` chain, as printed: the
    /// left-nested operands of the same operator, each with the
    /// parentheses the whole expression's text gives it.
    fn chain(&self) -> Vec<String> {
        let same = |x: &Expr| std::mem::discriminant(x) == std::mem::discriminant(self);
        let (Expr::Or(a, b) | Expr::And(a, b)) = self else {
            return vec![self.to_string()];
        };
        let mut pieces = if same(a) {
            a.chain()
        } else if a.prec() < self.prec() {
            vec![format!("({a})")]
        } else {
            vec![a.to_string()]
        };
        pieces.push(if b.prec() <= self.prec() {
            format!("({b})")
        } else {
            b.to_string()
        });
        pieces
    }

    pub(crate) fn prec(&self) -> u8 {
        match self {
            Expr::Or(..) => 1,
            Expr::And(..) => 2,
            Expr::Not(..) => 3,
            Expr::Cmp { .. } => 4,
            Expr::Arith {
                op: ArithOp::Add | ArithOp::Sub,
                ..
            } => 5,
            Expr::Arith { .. } => 6,
            Expr::Atom(_) => 7,
        }
    }

    fn fmt_child(
        &self,
        child: &Expr,
        needs_parens: bool,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        let _ = self;
        if needs_parens {
            write!(f, "({child})")
        } else {
            write!(f, "{child}")
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Binary operators are left-associative: an equal-precedence
            // LEFT child re-parses to the same tree without parens, an
            // equal-precedence RIGHT child does not.
            Expr::Or(a, b) | Expr::And(a, b) => {
                let kw = if matches!(self, Expr::Or(..)) {
                    "or"
                } else {
                    "and"
                };
                self.fmt_child(a, a.prec() < self.prec(), f)?;
                write!(f, " {kw} ")?;
                self.fmt_child(b, b.prec() <= self.prec(), f)
            }
            // A comparison under `not` gets parens for readability even
            // though `not a >= b` would re-parse identically.
            Expr::Not(x) => {
                f.write_str("not ")?;
                self.fmt_child(x, !matches!(**x, Expr::Atom(_) | Expr::Not(_)), f)
            }
            Expr::Cmp { op, lhs, rhs } => write!(f, "{lhs} {} {rhs}", op.symbol()),
            // Left-associative like `and`/`or`; `+ -` and `* /` are two
            // precedence levels, so `(a + b) * c` keeps its parens.
            Expr::Arith { op, lhs, rhs } => {
                self.fmt_child(lhs, lhs.prec() < self.prec(), f)?;
                write!(f, " {} ", op.symbol())?;
                self.fmt_child(rhs, rhs.prec() <= self.prec(), f)
            }
            Expr::Atom(o) => o.fmt(f),
        }
    }
}

/// `target.Port = value` — write a parameter (`Def=`) on an *extern* port;
/// the original value is preserved in the lockfile and restored when the
/// statement is removed from source. On managed blocks, parameters belong
/// in the argument list — assigning a managed port here is a validation
/// error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetDecl {
    pub target: PortRef,
    pub value: Value,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
    /// The line of the `(a, b, …).Port = value` statement this one was
    /// written in (#199): one statement per object everywhere, written
    /// back as the one line by [`Module::to_text`].
    pub bulk: Option<usize>,
}

pub use crate::lock::Attr;

/// `target.title = "…"`, `target.room = "…"`, `target.category = "…"` —
/// claim one attribute of an *extern* object: its title, or its
/// room/category binding. A room or category is named by the title of its
/// `Place`/`Category`. The original is preserved in the lockfile and
/// restored when the statement leaves the source, like a port assignment;
/// a room/category change carries along the object's descendants that
/// shared its old value (a device's inputs and outputs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrDecl {
    pub slug: String,
    pub attr: Attr,
    pub value: Value,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
    /// As [`SetDecl::bulk`]: `(a, b).room = "…"`.
    pub bulk: Option<usize>,
}

impl fmt::Display for AttrDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{} = {}", self.slug, self.attr, self.value)
    }
}

/// `let name = value` — a named constant. Referenced by bare identifier in
/// any value position (argument lists, extern assignments). Pure
/// substitution: the compiler resolves references before emitting `Def=`
/// values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetDecl {
    pub name: String,
    /// Always `Number`, `Str`, or `Unit` (constants cannot reference
    /// constants).
    pub value: Value,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `removed slug` — declares that a managed block's absence from source is
/// intentional: the next compile deletes it from the config and moves its
/// lockfile entry to a removal tombstone, which keeps deleting the
/// object from bases predating the deployment. Scoped to one slug and
/// reviewable in the diff (the in-language counterpart of Terraform's
/// `removed` block). The statement may be deleted right after the compile
/// that applies it (the tombstone carries the intent from there). Once
/// the removal has reached the deployed config, the compile ignores it
/// and `loxl lint` reports it (`stale-lifecycle`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedDecl {
    pub slug: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `page "<Title>"` — names the `<C Type="Page">` the block declarations
/// after it are (re)built on. Authoritative: on every compile a
/// governed block is pinned to a base page with this title — a pin that
/// still matches a page so titled is kept (titles need not be unique), any
/// other moves to the first matching page in document order, and a title no
/// page carries is a compile error — unless the statement names a room
/// (`page "<Title>" (room: "…")`): then the compiler creates the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageDecl {
    /// Display title of a `<C Type="Page">` in the base config.
    pub title: String,
    /// `room:` — the `Place` a page the compiler creates is assigned to.
    /// Only consulted when no page carries the title.
    pub room: Option<String>,
    /// `category:` — the created page's `Category`; default: the
    /// unassigned one.
    pub category: Option<String>,
    /// `was:` — the page's title before the source renamed it.
    pub was: Option<String>,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `moved old_slug -> new_slug` — renames a managed block's lockfile entry
/// so its identity (object and port UUIDs) survives a slug rename in source
/// (the in-language counterpart of Terraform's `moved` block). Idempotent:
/// once applied, a compile that finds `new_slug` already in the lock treats
/// the statement as done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedDecl {
    pub from: String,
    pub to: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// `template <name>(<params>) [-> <block>]` … `end` — a reusable body of
/// block, wire, and port-assignment statements. Body slugs are private to
/// the template: source names body block `hoch` of instance `sued` as
/// `sued.hoch`, and expansion turns it into the lock key `sued_hoch`.
/// Free identifiers (neither parameter nor body slug) resolve in the
/// module namespace after expansion — a template may capture module
/// externs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateDecl {
    /// PascalCase, like a block type: an instance is declared like a
    /// block. A v2 lowercase name parses and is refused by validation.
    pub name: String,
    pub params: Vec<TemplateParam>,
    /// `-> (Q: beschatten.Q, Alarm: alarm.Q)`: the instance's outputs,
    /// each a port of a body block or nested instance. `inst.Q` reads
    /// the first, a bare `inst` the first one listed.
    pub outputs: Vec<TemplateOutput>,
    /// v2's `-> <block>`, kept only so `fmt --write` can rewrite it
    /// into [`TemplateDecl::outputs`]; validation refuses it.
    pub primary: Option<String>,
    /// Block declarations, wires, port assignments, and comments.
    pub body: Vec<Item>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

/// One declared output of a template: `Name: block.Port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateOutput {
    /// PascalCase, like a port.
    pub name: String,
    /// The body port it stands for: a body block's, or `inner.Port` of
    /// a nested instance.
    pub port: PortRef,
}

/// The type of a template's value parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// A plain number, or one with a `%`, `K` or `°` suffix.
    Number,
    /// A number with a time unit (`3min`).
    Duration,
    /// A quoted string.
    Str,
    /// `on` or `off`.
    Bool,
}

impl ValueKind {
    pub const ALL: [ValueKind; 4] = [
        ValueKind::Number,
        ValueKind::Duration,
        ValueKind::Str,
        ValueKind::Bool,
    ];

    pub fn keyword(self) -> &'static str {
        match self {
            ValueKind::Number => "number",
            ValueKind::Duration => "duration",
            ValueKind::Str => "string",
            ValueKind::Bool => "bool",
        }
    }

    pub fn parse(s: &str) -> Option<ValueKind> {
        ValueKind::ALL.into_iter().find(|k| k.keyword() == s)
    }

    /// The kind a literal has, if it has one (a `let` reference has
    /// none until it is resolved).
    pub fn of(v: &Value) -> Option<ValueKind> {
        Some(match v {
            Value::Number(_) => ValueKind::Number,
            Value::Unit { unit, .. } if unit.is_time() => ValueKind::Duration,
            Value::Unit { .. } => ValueKind::Number,
            Value::Str(_) => ValueKind::Str,
            Value::Bool(_) => ValueKind::Bool,
            _ => return None,
        })
    }

    /// What a value of this kind looks like, for an error.
    pub fn example(self) -> &'static str {
        match self {
            ValueKind::Number => "a number like `28`",
            ValueKind::Duration => "a duration like `3min`",
            ValueKind::Str => "a quoted string",
            ValueKind::Bool => "`on` or `off`",
        }
    }
}

/// One parameter of a template header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateParam {
    /// `name: Type` — the instance passes an extern or block slug. The
    /// annotation is checked against the slug's declared type when that
    /// is known.
    Object { name: String, block_type: String },
    /// `name: number = 28` — a typed value parameter; without a default
    /// the instance must give it. `typed` is false for v2's `name = 28`,
    /// which validation refuses and `fmt --write` rewrites.
    Value {
        name: String,
        kind: ValueKind,
        default: Option<Value>,
        typed: bool,
    },
    /// `name: input` — a source the instance may feed in (`name: sensor`,
    /// `name: sensor.Q`, a list or an expression); the body binds it to
    /// a port (`Trigger: name`). An input not given leaves the port open.
    Input { name: String },
    /// `name: moods [= <set>]` — a named set of one kind, passed by
    /// its bare name. The only object parameter that takes a default.
    Set {
        name: String,
        kind: SetKind,
        default: Option<String>,
    },
}

/// The kinds of named set: each is declared as `<kind> <name>` … `end`
/// and written onto its block by a claim `<target>.<kind> = <name>`. A
/// template parameter can take any of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SetKind {
    Moods,
    Schedule,
    Tiles,
    Access,
    Recipients,
}

impl SetKind {
    /// Every kind, in the order messages list them.
    pub const ALL: [SetKind; 5] = [
        SetKind::Moods,
        SetKind::Schedule,
        SetKind::Tiles,
        SetKind::Access,
        SetKind::Recipients,
    ];

    pub fn parse(s: &str) -> Option<SetKind> {
        SetKind::ALL.into_iter().find(|k| k.keyword() == s)
    }

    pub fn keyword(self) -> &'static str {
        match self {
            SetKind::Moods => "moods",
            SetKind::Schedule => "schedule",
            SetKind::Tiles => "tiles",
            SetKind::Access => "access",
            SetKind::Recipients => "recipients",
        }
    }

    /// The right an `access` or `recipients` set holds.
    pub fn right(self) -> Option<RightKind> {
        match self {
            SetKind::Access => Some(RightKind::Access),
            SetKind::Recipients => Some(RightKind::Recipients),
            _ => None,
        }
    }

    /// `moods|schedule|tiles|access|recipients`, for messages.
    pub fn choices() -> String {
        SetKind::ALL.map(SetKind::keyword).join("|")
    }
}

impl TemplateParam {
    pub fn name(&self) -> &str {
        match self {
            TemplateParam::Object { name, .. }
            | TemplateParam::Value { name, .. }
            | TemplateParam::Set { name, .. }
            | TemplateParam::Input { name } => name,
        }
    }
}

impl fmt::Display for TemplateParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateParam::Object { name, block_type } => write!(f, "{name}: {block_type}"),
            // The canonical form is typed: a v2 `name = 28` prints as
            // `name: number = 28`, which is how `fmt --write` migrates it.
            TemplateParam::Value {
                name,
                kind,
                default: Some(d),
                ..
            } => write!(f, "{name}: {} = {d}", kind.keyword()),
            TemplateParam::Value {
                name,
                kind,
                default: None,
                ..
            } => write!(f, "{name}: {}", kind.keyword()),
            TemplateParam::Input { name } => write!(f, "{name}: input"),
            TemplateParam::Set {
                name,
                kind,
                default: Some(d),
            } => write!(f, "{name}: {} = {d}", kind.keyword()),
            TemplateParam::Set {
                name,
                kind,
                default: None,
            } => write!(f, "{name}: {}", kind.keyword()),
        }
    }
}

impl TemplateDecl {
    /// The body's blocks and named signals, in order.
    pub fn body_slugs(&self) -> impl Iterator<Item = &str> {
        self.body.iter().filter_map(|i| match i {
            Item::Block(b) => Some(b.slug.as_str()),
            Item::Signal(x) => Some(x.slug.as_str()),
            _ => None,
        })
    }

    /// The body's nested instances, in order.
    pub fn body_instances(&self) -> impl Iterator<Item = &BlockDecl> {
        self.body.iter().filter_map(|i| match i {
            Item::Instance(b) => Some(b),
            _ => None,
        })
    }

    /// The declared output `name`.
    pub fn output(&self, name: &str) -> Option<&TemplateOutput> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// The parameter `name`.
    pub fn param(&self, name: &str) -> Option<&TemplateParam> {
        self.params.iter().find(|p| p.name() == name)
    }

    /// Whether the name is written like a type (PascalCase): v3's form.
    pub fn is_type_named(&self) -> bool {
        self.name.starts_with(|c: char| c.is_ascii_uppercase())
    }
}

impl fmt::Display for TemplateOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.port)
    }
}

/// `test "<name>"` … `end` — an imperative simulator scenario. The
/// body reads top to bottom: port assignments inject signals, `tick`
/// advances simulated time, `expect` asserts a port's value, `clock` sets
/// the simulated wall-clock. `loxl test` groups the statements into
/// steps at the `tick` boundaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestDecl {
    /// Display name, quoted in source. Unique across the module.
    pub name: String,
    pub body: Vec<TestItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

/// One statement of a `test` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestItem {
    /// `slug.Port = value` — inject a signal, persistently for the rest
    /// of the scenario. On an output connector the injection overrides
    /// the block (how calendar-driven Mode blocks are driven in the sim).
    Inject(SetDecl),
    /// `tick <duration> [dt <seconds>]` — advance the simulation by that
    /// much simulated time, a whole number of program cycles of `dt`
    /// seconds each (default 1s; a unit value like `dt 100ms` scales).
    /// `step <n> [dt <seconds>]` advances `n` cycles.
    Tick(TickDecl),
    /// `expect slug.Port <cmp> <value>` — assert a port's value after the
    /// preceding `tick` or `step`.
    Expect(ExpectDecl),
    /// `clock HH:MM[:SS]` or `clock YYYY-MM-DD HH:MM[:SS]` — set the
    /// simulated wall-clock (drives DayTimer/astro blocks); it advances
    /// by `dt` each cycle.
    Clock(ClockDecl),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// The keyword of a [`TickDecl`]: `tick` advances by a duration, `step`
/// by a number of program cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickKind {
    Tick,
    Step,
}

impl TickKind {
    pub fn keyword(self) -> &'static str {
        match self {
            TickKind::Tick => "tick",
            TickKind::Step => "step",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickDecl {
    /// `tick` or `step`.
    pub kind: TickKind,
    /// What the statement advances, as written: a duration (a time
    /// `Unit` value, `tick 5min`), a count of program cycles (`step 3`),
    /// or a `let` constant holding the one the keyword takes.
    /// [`TickDecl::count`] turns it into cycles.
    pub amount: Value,
    /// Simulated seconds per cycle; `None` = the default (1s). `Number`,
    /// `Unit`, or a `let` constant naming one.
    pub dt: Option<Value>,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl TickDecl {
    /// The number of cycles, with `let` constants looked up in `lets`: a
    /// `step`'s count as written, or a `tick`'s duration divided by dt
    /// (which must divide it). `None` from `lets` for a constant means it
    /// is not known yet (the parser checks literals only); that gives
    /// `Ok(None)`. A bare number under `tick` and a duration under `step`
    /// are errors that name the other keyword.
    pub fn count<'v>(
        &'v self,
        lets: impl Fn(&str) -> Option<&'v Value>,
    ) -> std::result::Result<Option<u64>, String> {
        let deref = |v: &'v Value| match v {
            Value::Ref(name) => lets(name),
            other => Some(other),
        };
        let Some(amount) = deref(&self.amount) else {
            return Ok(None);
        };
        let kw = self.kind.keyword();
        let n = match (self.kind, amount) {
            (TickKind::Tick, Value::Number(_)) => {
                return Err(format!(
                    "`tick` takes a duration (`tick 5s`); `step` counts program cycles. \
                     Write `step {amount}` instead of `tick {amount}`."
                ));
            }
            (TickKind::Step, Value::Unit { unit, .. }) if unit.is_time() => {
                return Err(format!(
                    "`step` counts program cycles; `tick` takes a duration. \
                     Write `tick {amount}` instead of `step {amount}`."
                ));
            }
            (TickKind::Step, Value::Number(n)) => n.parse::<u64>().map_err(|_| {
                format!(
                    "`step {}`: the count is a positive whole number",
                    self.amount
                )
            })?,
            (TickKind::Tick, Value::Unit { unit, .. }) if unit.is_time() => {
                let dt_secs = match &self.dt {
                    None => Cow::Borrowed("1"),
                    Some(dt) => match deref(dt) {
                        None => return Ok(None),
                        Some(Value::Number(n)) => Cow::Borrowed(n.as_str()),
                        Some(v @ Value::Unit { unit, .. }) if unit.is_time() => {
                            v.literal().ok_or_else(|| format!("`dt {dt}` overflows"))?
                        }
                        Some(_) => return Err(dt_error(dt)),
                    },
                };
                let total = amount
                    .literal()
                    .ok_or_else(|| format!("`tick {}` overflows", self.amount))?;
                whole_ratio(&total, &dt_secs).ok_or_else(|| {
                    let dt = self.dt.as_ref().map_or("1s".to_string(), |v| v.to_string());
                    format!(
                        "`tick {}` is not a whole number of `dt {dt}` cycles. Make the duration a multiple of dt.",
                        self.amount
                    )
                })?
            }
            (TickKind::Tick, _) => {
                return Err(format!(
                    "`tick {}`: a tick takes a duration (`tick 90s`, `tick 5min`)",
                    self.amount
                ));
            }
            (TickKind::Step, _) => {
                return Err(format!(
                    "`step {}`: a step takes a number of program cycles (`step 3`)",
                    self.amount
                ));
            }
        };
        if n == 0 {
            return Err(format!(
                "`{kw} {}` advances nothing. Use at least 1.",
                self.amount
            ));
        }
        Ok(Some(n))
    }
}

/// The error for a `dt` that is no number of seconds or duration.
pub(crate) fn dt_error(dt: &Value) -> String {
    format!(
        "`dt {dt}`: the cycle length is a number of seconds or a duration (`dt 0.1`, `dt 100ms`)"
    )
}

/// `a / b` for two exact decimal numbers when the quotient is a whole
/// number (`whole_ratio("300", "0.5") == Some(600)`).
pub(crate) fn whole_ratio(a: &str, b: &str) -> Option<u64> {
    let split = |d: &str| -> Option<(u128, u32)> {
        let (int, frac) = d.split_once('.').unwrap_or((d, ""));
        Some((format!("{int}{frac}").parse().ok()?, frac.len() as u32))
    };
    let ((ma, sa), (mb, sb)) = (split(a)?, split(b)?);
    let scale = sa.max(sb);
    let ma = ma.checked_mul(10u128.checked_pow(scale - sa)?)?;
    let mb = mb.checked_mul(10u128.checked_pow(scale - sb)?)?;
    if mb == 0 || ma % mb != 0 {
        return None;
    }
    u64::try_from(ma / mb).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectDecl {
    pub port: PortRef,
    pub cmp: TestCmp,
    /// Always numeric: `Number`, `Unit`, `Bool`, or a `let` reference.
    pub value: Value,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockDecl {
    /// `HH:MM[:SS]` or `YYYY-MM-DD HH:MM[:SS]`, canonical (two-digit
    /// hours, no zero seconds — like a time of day value).
    pub spec: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

/// Comparators the simulator supports in `expect`. `~=` passes within
/// 5% of the expected value; `!=` fails where `==` would pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestCmp {
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
    Approx,
}

impl TestCmp {
    pub fn symbol(self) -> &'static str {
        match self {
            TestCmp::Eq => "==",
            TestCmp::Ne => "!=",
            TestCmp::Ge => ">=",
            TestCmp::Gt => ">",
            TestCmp::Le => "<=",
            TestCmp::Lt => "<",
            TestCmp::Approx => "~=",
        }
    }
}

impl fmt::Display for TestCmp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

impl fmt::Display for TestItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tail = |c: &Option<String>| c.as_ref().map(|t| format!(" #{t}")).unwrap_or_default();
        match self {
            TestItem::Inject(s) => write!(f, "{} = {}{}", s.target, s.value, tail(&s.comment)),
            TestItem::Tick(t) => {
                write!(f, "{} {}", t.kind.keyword(), t.amount)?;
                if let Some(dt) = &t.dt {
                    write!(f, " dt {dt}")?;
                }
                f.write_str(&tail(&t.comment))
            }
            TestItem::Expect(e) => write!(
                f,
                "expect {} {} {}{}",
                e.port,
                e.cmp,
                e.value,
                tail(&e.comment)
            ),
            TestItem::Clock(c) => write!(f, "clock {}{}", c.spec, tail(&c.comment)),
            TestItem::Comment(text) => write!(f, "#{text}"),
        }
    }
}

/// `tiles <name>` … `end` — a named set of Touch Pure Flex tile programs.
/// Declares nothing in the config by itself; each
/// `<device>.tiles = <name>` claim writes it onto one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilesDecl {
    pub name: String,
    pub body: Vec<TilesItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

impl TilesDecl {
    pub fn tiles(&self) -> impl Iterator<Item = &TileDecl> {
        self.body.iter().filter_map(|i| match i {
            TilesItem::Tile(t) => Some(t),
            TilesItem::Comment(_) => None,
        })
    }
}

/// One statement of a `tiles` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TilesItem {
    Tile(TileDecl),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// `tile <i>(click: "…", up: "…", down: "…", text: "…", to: <slug>, …)` —
/// the program of the existing tile `i="<i>"`. Shares the argument-list
/// shape of a block declaration (multi-line, comments). The keys and
/// their meaning are in [`super::tiles::program`]. `tile <i>()`
/// clears every function of the tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileDecl {
    pub index: u32,
    pub args: Vec<ArgItem>,
    /// Trailing `#` comment on the `tile` line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the closing `)` line of a multi-line list.
    pub close_comment: Option<String>,
}

impl TileDecl {
    pub fn bindings(&self) -> impl Iterator<Item = &Binding> {
        self.args.iter().filter_map(|a| match a {
            ArgItem::Binding(b) => Some(b),
            ArgItem::Comment(_) => None,
        })
    }
}

/// `<device>.tiles = <set>` — claim the tile programs of an extern Touch
/// Pure Flex. Like a `Code:` program the claim keeps no lock
/// state: withdrawing it leaves the last pushed programs in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilesClaim {
    pub slug: String,
    pub tiles: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for TilesClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.tiles = {}", self.slug, self.tiles)
    }
}

/// `access <name>` … `end` — a named set of access rights (`TIM=`) for
/// NFC Code Touches: every user and group that may open one, each with
/// the access schedule that says when. `recipients <name>` … `end` — a
/// named set of push notification recipients (`ACT=`). Like a `moods`
/// set it declares nothing by itself; each claim
/// `<block>.access = <name>` (`.recipients`) makes it the block's whole
/// set of these rights. Users, groups and schedules stay with Loxone
/// Config and the app and are named by title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDecl {
    /// Which right the set holds.
    pub right: RightKind,
    pub name: String,
    pub body: Vec<AccessItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

impl AccessDecl {
    pub fn grants(&self) -> impl Iterator<Item = &AccessGrant> {
        self.body.iter().filter_map(|i| match i {
            AccessItem::Grant(g) => Some(g),
            AccessItem::Comment(_) => None,
        })
    }
}

/// `<block>.access = <name>` or `<block>.recipients = <name>` — the
/// access rights of an NFC Code Touch or the recipients of a push
/// notification, extern or managed, become those of the named set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessClaim {
    pub slug: String,
    pub right: RightKind,
    pub set: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for AccessClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{} = {}", self.slug, self.right.keyword(), self.set)
    }
}

/// One statement of an `access` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessItem {
    Grant(AccessGrant),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// The right a rights declaration owns: the attribute of `<PRM>` it
/// writes, on which block type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RightKind {
    /// `access`: `TIM=` on an NFC Code Touch.
    Access,
    /// `recipients`: `ACT=` on a push notification.
    Recipients,
}

impl RightKind {
    pub fn keyword(self) -> &'static str {
        self.set_kind().keyword()
    }

    /// The set kind that holds this right.
    pub fn set_kind(self) -> SetKind {
        match self {
            RightKind::Access => SetKind::Access,
            RightKind::Recipients => SetKind::Recipients,
        }
    }

    /// What the rights are called in messages.
    pub fn rights_noun(self) -> &'static str {
        match self {
            RightKind::Access => "access rights",
            RightKind::Recipients => "recipients",
        }
    }

    /// The block type the declaration applies to.
    pub fn block_type(self) -> &'static str {
        match self {
            RightKind::Access => ACCESS_BLOCK_TYPE,
            RightKind::Recipients => crate::connectors::MESSAGE_REF_TARGET,
        }
    }

    /// What the block is called in messages.
    pub fn block_noun(self) -> &'static str {
        match self {
            RightKind::Access => "an NFC Code Touch",
            RightKind::Recipients => "a push notification",
        }
    }
}

/// `user "<title>": "<schedule>"` or `group "<title>": "<schedule>"` in an
/// `access` body; `user "<title>"` or `group "<title>"` in a `recipients`
/// body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessGrant {
    pub kind: PrincipalKind,
    /// The user's or group's title.
    pub principal: String,
    /// The access schedule's title; `None` in a `recipients` body.
    pub schedule: Option<String>,
    /// Trailing `#` comment, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for AccessGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind.as_str(), quote(&self.principal))?;
        match &self.schedule {
            Some(schedule) => write!(f, ": {}", quote(schedule)),
            None => Ok(()),
        }
    }
}

/// `schedule <name>` … `end` — a named DayTimer schedule: per
/// operating mode, the intervals the timer is on and their values. Like a
/// `tiles` set it declares nothing by itself; each
/// `<timer>.schedule = <name>` claim writes it onto one DayTimer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDecl {
    pub name: String,
    pub body: Vec<ScheduleItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

impl ScheduleDecl {
    pub fn lines(&self) -> impl Iterator<Item = &ScheduleLine> {
        self.body.iter().filter_map(|i| match i {
            ScheduleItem::Line(l) => Some(l),
            ScheduleItem::Comment(_) => None,
        })
    }
}

/// One statement of a `schedule` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleItem {
    Line(ScheduleLine),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// `mon tue 06:00-08:00 = 21.5, 17:00-22:00` — the days (operating-mode
/// keywords, kept as written: `weekdays` stays `weekdays`; a `Mode` by
/// slug; or a mode by title) and their intervals. No intervals (`holiday off`) lists the
/// modes with the timer off all day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleLine {
    pub days: Vec<Day>,
    pub intervals: Vec<Interval>,
    /// Trailing `#` comment, verbatim.
    pub comment: Option<String>,
}

/// The days of a schedule line: a built-in keyword (`mon`, `weekdays`,
/// `heating`, …), a `Mode` the module declares or externs by its slug
/// (`party`), or another operating mode of the config by its title
/// (`"Party"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Day {
    Keyword(String),
    Slug(String),
    Title(String),
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Day::Keyword(k) | Day::Slug(k) => f.write_str(k),
            Day::Title(title) => f.write_str(&quote(title)),
        }
    }
}

/// `HH:MM-HH:MM [= value] [activate]`, times in minutes of the day
/// (`24:00` = 1440).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interval {
    pub from: u16,
    pub to: u16,
    /// The output value while on, as a number literal; `None` is a digital
    /// timer's `1`.
    pub value: Option<String>,
    /// `activate` — the interval needs an activation (`NeedActivate`).
    pub activate: bool,
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hm = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
        write!(f, "{}-{}", hm(self.from), hm(self.to))?;
        if let Some(v) = &self.value {
            write!(f, " = {v}")?;
        }
        if self.activate {
            f.write_str(" activate")?;
        }
        Ok(())
    }
}

impl fmt::Display for ScheduleLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days: Vec<String> = self.days.iter().map(Day::to_string).collect();
        f.write_str(&days.join(" "))?;
        if self.intervals.is_empty() {
            f.write_str(" off")?;
        }
        for (i, iv) in self.intervals.iter().enumerate() {
            write!(f, "{}{iv}", if i == 0 { " " } else { ", " })?;
        }
        if let Some(c) = &self.comment {
            write!(f, " #{c}")?;
        }
        Ok(())
    }
}

/// `<timer>.schedule = <name>` — claim the schedule of a DayTimer.
/// No lock state, like a tiles claim: withdrawing it leaves the last
/// written schedule in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleClaim {
    pub slug: String,
    pub schedule: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for ScheduleClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.schedule = {}", self.slug, self.schedule)
    }
}

/// `moods <name>` … `end` — a named set of LightController2 moods:
/// per mood its name and the value of each lighting circuit. Like a
/// `schedule` it declares nothing by itself; each
/// `<controller>.moods = <name>` claim writes it onto one controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoodsDecl {
    pub name: String,
    pub body: Vec<MoodsItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

impl MoodsDecl {
    pub fn moods(&self) -> impl Iterator<Item = &MoodLine> {
        self.body.iter().filter_map(|i| match i {
            MoodsItem::Mood(m) => Some(m),
            MoodsItem::Comment(_) => None,
        })
    }
}

/// One statement of a `moods` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoodsItem {
    Mood(MoodLine),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// `"Kochen": all on, AQ3 temp(80%, 2700K)` — a mood's name (the app's
/// mood title) and its circuit values, in order. A circuit no setting
/// names is off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoodLine {
    pub name: String,
    /// `"Kochen" was "Küche"`: the mood's name before a rename.
    pub was: Option<String>,
    pub settings: Vec<MoodSetting>,
    /// Trailing `#` comment, verbatim.
    pub comment: Option<String>,
}

/// `AQ3 temp(80%, 2700K)` or `all on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoodSetting {
    /// The circuit number (`AQ<n>`); `None` is `all` — every circuit.
    pub circuit: Option<u8>,
    pub value: crate::moods::MoodValue,
}

impl fmt::Display for MoodSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.circuit {
            Some(n) => write!(f, "AQ{n} {}", self.value),
            None => write!(f, "all {}", self.value),
        }
    }
}

impl fmt::Display for MoodLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&quote(&self.name))?;
        if let Some(was) = &self.was {
            write!(f, " was {}", quote(was))?;
        }
        f.write_str(":")?;
        for (i, s) in self.settings.iter().enumerate() {
            write!(f, "{}{s}", if i == 0 { " " } else { ", " })?;
        }
        if let Some(c) = &self.comment {
            write!(f, " #{c}")?;
        }
        Ok(())
    }
}

/// `<controller>.moods = <name>` — claim the moods of a LightController2.
/// Allowed in a template body, so one declaration sets up every
/// room the template stamps out. No lock state: withdrawing it leaves the
/// last written moods in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoodsClaim {
    pub slug: String,
    pub moods: String,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for MoodsClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.moods = {}", self.slug, self.moods)
    }
}

/// `<central>.members = (a, b, …)` — the member list (`rec=`) of a
/// CentralLight (LightController2 members) or a CentralShade
/// (AutoJalousie members), in the order written. An empty list `()`
/// leaves the central without members. Each member is a managed block or
/// an extern. No lock state: withdrawing the claim leaves the last
/// written list in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembersClaim {
    pub slug: String,
    pub members: Vec<String>,
    /// Trailing `#` comment on the statement line, verbatim.
    pub comment: Option<String>,
}

impl fmt::Display for MembersClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.members = ({})", self.slug, self.members.join(", "))
    }
}

/// `rule <slug>` … `end` — an extern Automatic Designer rule
/// (`AutopilotRule`) as source: whether it is active, the
/// conditions that must all hold, and the commands it then sends. The
/// declaration owns exactly that part of the rule's `APC=` payload; its
/// name, description and every field Lox Logic does not know stay as they
/// are. Like `access` it keeps no lock state (a named rule does).
///
/// `rule <slug> "Title"` declares a rule by its name instead: the
/// base's rule of that title, or a new one the compile creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDecl {
    pub slug: String,
    /// The rule's name (`Title=`, the payload's `name`) when the
    /// declaration owns the rule itself; `None` for an extern rule.
    pub title: Option<String>,
    pub body: Vec<RuleItem>,
    /// Trailing `#` comment on the header line, verbatim.
    pub comment: Option<String>,
    /// Trailing `#` comment on the `end` line, verbatim.
    pub end_comment: Option<String>,
}

impl RuleDecl {
    pub fn stmts(&self) -> impl Iterator<Item = &RuleStmt> {
        self.body.iter().filter_map(|i| match i {
            RuleItem::Stmt(s) => Some(s),
            RuleItem::Comment(_) => None,
        })
    }

    /// The objects the body names: action targets, the blocks its
    /// conditions watch and the modes it names by slug.
    pub fn slugs(&self) -> impl Iterator<Item = &str> {
        self.stmts().filter_map(|st| match &st.kind {
            RuleStmtKind::Then { target, .. }
            | RuleStmtKind::State { target, .. }
            | RuleStmtKind::Mode {
                mode: ModeName::Slug(target),
                ..
            }
            | RuleStmtKind::ThenMode {
                mode: ModeName::Slug(target),
                ..
            } => Some(target.as_str()),
            _ => None,
        })
    }
}

/// One line of a `rule` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleItem {
    Stmt(RuleStmt),
    /// Whole-line `#` comment, verbatim.
    Comment(String),
}

/// A statement of a `rule` body, with its trailing comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleStmt {
    pub kind: RuleStmtKind,
    /// Trailing `#` comment, verbatim.
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleStmtKind {
    /// `active` / `inactive`.
    Active(bool),
    /// `when time HH:MM` — minutes since midnight.
    Time(u16),
    /// `when weekday mon tue …` — day keywords as written (`weekdays`,
    /// `weekend`, `daily` stay as written).
    Weekday(Vec<String>),
    /// `then <slug> "<command>"` — the app command sent to a block.
    Then { target: String, command: String },
    /// `when <slug>.<state> <op> <value>` — a block's state: the
    /// state as the app names it (`active`, `position`, `value`, …), a
    /// comparison and a number, `on` (1) or `off` (0), as written.
    State {
        target: String,
        state: String,
        op: CmpOp,
        value: String,
    },
    /// `when mode <mode>` / `when mode <mode> off` — an operating mode is
    /// active (or not).
    Mode { mode: ModeName, on: bool },
    /// `then mode <mode> on|off` — switch an operating mode.
    ThenMode { mode: ModeName, on: bool },
    /// `when weather <field> <op> <value>` — a weather value.
    Weather {
        field: String,
        op: CmpOp,
        value: String,
    },
    /// `when day <op> <n>` — the day of the month.
    Day { op: CmpOp, value: String },
    /// `when daylight` / `when daylight off`.
    Daylight(bool),
    /// `when sunrise|sunset|dawn|dusk` — the clock's pulse.
    Sun(String),
    /// `when date YYYY-MM-DD` — that day.
    Date(String),
    /// `then notify "<subject>" "<text>"` — a push notification.
    Notify { subject: String, text: String },
    /// `then mail "<to>" "<subject>" "<text>"` — through the cloud
    /// mailer.
    Mail {
        to: String,
        subject: String,
        text: String,
    },
    /// `then wait <duration>` — the duration as written (`5s`, `500ms`,
    /// `2min`).
    Wait(String),
    /// `then message <severity> "<subject>" "<text>" [admins]` — a
    /// system message.
    Message {
        severity: String,
        subject: String,
        text: String,
        admins: bool,
    },
    /// `or` — the conditions after it are another group: the rule runs
    /// when all conditions of one group hold.
    Or,
}

/// An operating mode in a rule: a `Mode` the module declares or externs
/// by its slug, or another mode of the config by its title (as in a
/// schedule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeName {
    Slug(String),
    Title(String),
}

impl fmt::Display for ModeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModeName::Slug(s) => f.write_str(s),
            ModeName::Title(t) => f.write_str(&quote(t)),
        }
    }
}

/// The one spelling of an operating mode, as far as the source tells it.
/// A built-in mode in a schedule is its day word (`mon`); a mode the
/// module declares or externs is its slug; any other mode is its title.
/// A slug that is a day word cannot name a mode in a schedule (the day
/// wins), so there that mode stays a title.
#[derive(Debug, Clone, Default)]
pub struct ModeSpellings {
    /// Title → slug: managed `Mode`s by title (the slug when untitled),
    /// externs matched by `title:`. A title two of them share is left out.
    slugs: BTreeMap<String, String>,
    /// Slug → day word: externs of a built-in mode by its fixed UUID.
    days: BTreeMap<String, &'static str>,
}

impl ModeSpellings {
    /// The spellings the `Mode`s of `modules` (the fragments of one
    /// module) give.
    pub fn of<'a>(modules: impl IntoIterator<Item = &'a Module>) -> ModeSpellings {
        let mut slugs: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut days = BTreeMap::new();
        let mut add = |title: &str, slug: &str| {
            slugs
                .entry(title.to_string())
                .and_modify(|s| {
                    if s.as_deref() != Some(slug) {
                        *s = None;
                    }
                })
                .or_insert_with(|| Some(slug.to_string()));
        };
        for m in modules {
            for item in &m.items {
                match item {
                    Item::Block(b) if b.block_type == "Mode" => {
                        add(b.title.as_deref().unwrap_or(&b.slug), &b.slug);
                    }
                    Item::Extern(e) if e.block_type == "Mode" => match &e.match_spec {
                        MatchSpec::Title(t) => add(t, &e.slug),
                        MatchSpec::Uuid(u) => {
                            if let Some(day) = crate::logic::schedule::builtin_day(u) {
                                days.insert(e.slug.clone(), day);
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        ModeSpellings {
            slugs: slugs
                .into_iter()
                .filter_map(|(t, s)| Some((t, s?)))
                .collect(),
            days,
        }
    }

    /// The spelling a rule should use for `mode`, if it is another.
    pub fn in_rule(&self, mode: &ModeName) -> Option<ModeName> {
        match mode {
            ModeName::Title(t) => self.slugs.get(t).map(|s| ModeName::Slug(s.clone())),
            ModeName::Slug(_) => None,
        }
    }

    /// The spelling a schedule line should use for `day`, if it is
    /// another.
    pub fn in_schedule(&self, day: &Day) -> Option<Day> {
        match day {
            Day::Title(t) => self
                .slugs
                .get(t)
                .filter(|s| !crate::logic::schedule::is_day(s))
                .map(|s| Day::Slug(s.clone())),
            Day::Slug(s) => self.days.get(s).map(|d| Day::Keyword(d.to_string())),
            Day::Keyword(_) => None,
        }
    }

    /// The spelling a calendar entry's `switches:` should use for the
    /// mode `v` names, if it is another: as in a schedule.
    pub fn in_calendar(&self, v: &Value) -> Option<Value> {
        let day = match v {
            Value::Ref(w) if crate::logic::schedule::is_day(w) => return None,
            Value::Ref(s) => Day::Slug(s.clone()),
            Value::Str(t) => Day::Title(t.clone()),
            _ => return None,
        };
        Some(match self.in_schedule(&day)? {
            Day::Keyword(k) | Day::Slug(k) => Value::Ref(k),
            Day::Title(t) => Value::Str(t),
        })
    }

    /// Rewrite every mode reference of `module` in its one spelling.
    /// `loxl fmt` runs it with the spellings of the whole module. A
    /// calendar entry's built-in mode number (`CalType: 10`) becomes its
    /// day word (`switches: heating`), and its stored date (`Mode: 4,
    /// Month: 10, …`) its date (`from: 10-01, to: 04-30`).
    pub fn apply(&self, module: &mut Module) {
        for item in &mut module.items {
            match item {
                Item::Block(b) if b.block_type == "CalendarEntry" => {
                    for arg in &mut b.args {
                        let ArgItem::Binding(binding) = arg else {
                            continue;
                        };
                        let BindingKind::Param(v) = &mut binding.kind else {
                            continue;
                        };
                        if binding.port == crate::logic::calendar::CAL_TYPE
                            && let Value::Number(n) = v
                            && let Some(word) = n
                                .parse()
                                .ok()
                                .and_then(crate::logic::calendar::builtin_value)
                        {
                            binding.port = crate::logic::calendar::SWITCHES.to_string();
                            *v = word;
                        } else if binding.port == crate::logic::calendar::SWITCHES
                            && let Some(new) = self.in_calendar(v)
                        {
                            *v = new;
                        }
                    }
                    crate::logic::calendar::rewrite_raw_date(b);
                }
                Item::Rule(r) => {
                    for st in &mut r.body {
                        if let RuleItem::Stmt(st) = st
                            && let RuleStmtKind::Mode { mode, .. }
                            | RuleStmtKind::ThenMode { mode, .. } = &mut st.kind
                            && let Some(m) = self.in_rule(mode)
                        {
                            *mode = m;
                        }
                    }
                }
                Item::Schedule(s) => {
                    for line in &mut s.body {
                        if let ScheduleItem::Line(l) = line {
                            for d in &mut l.days {
                                if let Some(new) = self.in_schedule(d) {
                                    *d = new;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl fmt::Display for RuleStmtKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleStmtKind::Active(true) => f.write_str("active"),
            RuleStmtKind::Active(false) => f.write_str("inactive"),
            RuleStmtKind::Time(m) => write!(f, "when time {:02}:{:02}", m / 60, m % 60),
            RuleStmtKind::Weekday(days) => write!(f, "when weekday {}", days.join(" ")),
            // A one-word command is written bare (`then pumpe on`).
            RuleStmtKind::Then { target, command } if is_bare_command(command) => {
                write!(f, "then {target} {command}")
            }
            RuleStmtKind::Then { target, command } => {
                write!(f, "then {target} {}", quote(command))
            }
            RuleStmtKind::State {
                target,
                state,
                op,
                value,
            } => write!(f, "when {target}.{state} {} {value}", op.symbol()),
            RuleStmtKind::Mode { mode, on: true } => write!(f, "when mode {mode}"),
            RuleStmtKind::Mode { mode, on: false } => write!(f, "when mode {mode} off"),
            RuleStmtKind::ThenMode { mode, on } => {
                write!(f, "then mode {mode} {}", if *on { "on" } else { "off" })
            }
            RuleStmtKind::Or => f.write_str("or"),
            RuleStmtKind::Weather { field, op, value } => {
                write!(f, "when weather {field} {} {value}", op.symbol())
            }
            RuleStmtKind::Day { op, value } => write!(f, "when day {} {value}", op.symbol()),
            RuleStmtKind::Daylight(true) => f.write_str("when daylight"),
            RuleStmtKind::Daylight(false) => f.write_str("when daylight off"),
            RuleStmtKind::Sun(w) => write!(f, "when {w}"),
            RuleStmtKind::Date(d) => write!(f, "when date {d}"),
            RuleStmtKind::Notify { subject, text } => {
                write!(f, "then notify {} {}", quote(subject), quote(text))
            }
            RuleStmtKind::Mail { to, subject, text } => {
                write!(
                    f,
                    "then mail {} {} {}",
                    quote(to),
                    quote(subject),
                    quote(text)
                )
            }
            RuleStmtKind::Wait(d) => write!(f, "then wait {d}"),
            RuleStmtKind::Message {
                severity,
                subject,
                text,
                admins,
            } => {
                write!(
                    f,
                    "then message {severity} {} {}",
                    quote(subject),
                    quote(text)
                )?;
                if *admins {
                    f.write_str(" admins")?;
                }
                Ok(())
            }
        }
    }
}

/// A rule command that is one word (`on`, `pulse`, `fullup`): written
/// bare, canonically. Anything with spaces, digits first, or
/// punctuation stays quoted.
pub fn is_bare_command(command: &str) -> bool {
    let mut c = command.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic())
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The block type a `rule` declaration applies to.
pub const RULE_BLOCK_TYPE: &str = "AutopilotRule";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PortRef {
    pub slug: String,
    pub port: String,
}

impl fmt::Display for PortRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // An empty port is a bare name: the object's default output,
        // resolved on the expanded module.
        if self.port.is_empty() {
            f.write_str(&self.slug)
        } else {
            write!(f, "{}.{}", self.slug, self.port)
        }
    }
}

/// The block type an `access` declaration applies to: the NFC Code
/// Touch block, the only type with schedule rights (`TIM=`) in the
/// observed configs.
pub const ACCESS_BLOCK_TYPE: &str = "NfcCodeTouch";

/// What a declared name refers to, for reference checking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameKind {
    Extern,
    Block,
    /// A named signal: a managed block once desugared.
    Signal,
    Let,
    Template,
    Instance,
    Tiles,
    Schedule,
    Moods,
    /// An `access` or `recipients` set.
    Rights(RightKind),
}

impl NameKind {
    fn describe(self) -> &'static str {
        match self {
            NameKind::Extern => "an extern",
            NameKind::Block => "a managed block",
            NameKind::Signal => "a named signal",
            NameKind::Let => "a `let` constant",
            NameKind::Template => "a template",
            NameKind::Instance => "a template instance",
            NameKind::Tiles => "a `tiles` set",
            NameKind::Schedule => "a `schedule`",
            NameKind::Moods => "a `moods` set",
            NameKind::Rights(RightKind::Access) => "an `access` set",
            NameKind::Rights(RightKind::Recipients) => "a `recipients` set",
        }
    }
}

impl Module {
    pub fn parse(src: &str) -> Result<Module> {
        let module = super::parser::parse(src)?;
        module.validate()?;
        Ok(module)
    }

    /// Turn every call of a template this module declares into an
    /// instance: `x = Fassade(…)` is a block declaration until the
    /// callee is known to be a template, in this file or a sibling.
    /// Template bodies are classified too (a nested instance).
    pub fn classify_instances(&mut self) {
        let templates = self.template_names();
        self.classify_instances_of(&templates);
    }

    /// The names of the templates this module declares.
    pub fn template_names(&self) -> std::collections::BTreeSet<String> {
        self.items
            .iter()
            .filter_map(|i| match i {
                Item::Template(t) => Some(t.name.clone()),
                _ => None,
            })
            .collect()
    }

    /// [`Module::classify_instances`] with the templates of the whole
    /// module, for a fragment parsed on its own.
    pub fn classify_instances_of(&mut self, templates: &std::collections::BTreeSet<String>) {
        if templates.is_empty() {
            return;
        }
        fn classify(items: &mut [Item], templates: &std::collections::BTreeSet<String>) {
            for item in items {
                match item {
                    Item::Block(b) if templates.contains(&b.block_type) => {
                        let call = std::mem::replace(
                            b,
                            BlockDecl {
                                slug: String::new(),
                                block_type: String::new(),
                                title: None,
                                args: Vec::new(),
                                comment: None,
                                close_comment: None,
                            },
                        );
                        *item = Item::Instance(call);
                    }
                    Item::Template(t) => classify(&mut t.body, templates),
                    _ => {}
                }
            }
        }
        classify(&mut self.items, templates);
    }

    /// Parse one file of a multi-file module. Syntax and statement-local
    /// checks run; name resolution does not — a fragment may reference
    /// slugs declared in a sibling file. Concatenate the fragments'
    /// `items` in file order and run [`Module::validate`] on the whole.
    pub fn parse_fragment(src: &str) -> Result<Module> {
        super::parser::parse(src)
    }

    /// The module of a directory: the fragments' items in file order, an
    /// [`Item::FragmentEnd`] behind each, so a `page` statement governs
    /// only the rest of its own file. Name resolution has not run; call
    /// [`Module::validate`] (or expand first) on the result.
    pub fn from_fragments(fragments: impl IntoIterator<Item = Module>) -> Module {
        let mut items = Vec::new();
        for f in fragments {
            items.extend(f.items);
            items.push(Item::FragmentEnd);
        }
        let mut module = Module { items };
        module.classify_instances();
        module
    }

    /// Read every `file("…")` value relative to `dir` — the directory
    /// of the `.loxl` file these items were parsed from — so each fragment
    /// resolves its own paths before the merge. CRLF becomes LF: Loxone's
    /// own program text carries bare LF (502 LF and no CR in a real program),
    /// so an editor's line endings never reach the config.
    pub fn load_files(&mut self, dir: &std::path::Path) -> Result<()> {
        self.load_files_with(dir, &|p| std::fs::read_to_string(p))
    }

    /// [`Module::load_files`] with the files' text from `read`, for an
    /// editor whose text is not on disk yet.
    pub fn load_files_with(
        &mut self,
        dir: &std::path::Path,
        read: &dyn Fn(&std::path::Path) -> std::io::Result<String>,
    ) -> Result<()> {
        fn load(
            items: &mut [Item],
            dir: &std::path::Path,
            read: &dyn Fn(&std::path::Path) -> std::io::Result<String>,
        ) -> Result<()> {
            for item in items {
                let args = match item {
                    Item::Block(b) | Item::Instance(b) => &mut b.args,
                    Item::Defaults(d) => &mut d.args,
                    Item::Template(t) => {
                        load(&mut t.body, dir, read)?;
                        continue;
                    }
                    _ => continue,
                };
                for arg in args {
                    if let ArgItem::Binding(Binding {
                        kind: BindingKind::Param(Value::File { path, text }),
                        ..
                    }) = arg
                    {
                        let full = dir.join(&*path);
                        let raw = read(&full).map_err(|e| {
                            Error::Compile(format!(
                                "`file({})`: {}: {e}",
                                quote(path),
                                full.display()
                            ))
                        })?;
                        *text = Some(raw.replace("\r\n", "\n"));
                    }
                }
            }
            Ok(())
        }
        load(&mut self.items, dir, read)
    }

    /// Whether `name` declares a block, extern, signal or instance of
    /// this module, or a `let` alias of a port: a bare `name` in a value
    /// position then stands for a port, not a value.
    pub fn names_object(&self, name: &str) -> bool {
        let base = name.split_once('.').map_or(name, |(a, _)| a);
        self.items.iter().any(|i| match i {
            Item::Extern(e) => e.slug == base,
            Item::Block(b) | Item::Instance(b) => b.slug == base,
            Item::Signal(x) => x.slug == base,
            Item::Owned(o) => o.slug == base,
            Item::Let(l) => l.name == base && matches!(l.value, Value::Port(_)),
            _ => false,
        })
    }

    pub fn externs(&self) -> impl Iterator<Item = &ExternDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Extern(e) => Some(e),
            _ => None,
        })
    }

    /// What hardware declarations own (only in an expanded module).
    pub fn owned(&self) -> impl Iterator<Item = &OwnedDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Owned(o) => Some(o),
            _ => None,
        })
    }

    pub fn blocks(&self) -> impl Iterator<Item = &BlockDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Block(b) => Some(b),
            _ => None,
        })
    }

    /// Drop every statement that makes `slug` an extern — its `extern`
    /// declaration, the wires, expressions and assignments onto its ports,
    /// its attribute claims — when the object is promoted to a managed
    /// block that states them as arguments. Reports whether anything went.
    pub fn strip_extern(&mut self, slug: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| match i {
            Item::Extern(e) => e.slug != slug,
            Item::Wire(w) => w.to.slug != slug,
            Item::ExprWire(w) => w.to.slug != slug,
            Item::Set(s) => s.target.slug != slug,
            // `.room`/`.category` hold on a managed block.
            Item::Attr(a) => a.slug != slug || a.attr != Attr::Title,
            // An extern rule's edits: a promoted rule is declared
            // by name, with its whole payload.
            Item::Rule(r) => r.title.is_some() || r.slug != slug,
            _ => true,
        });
        self.items.len() != before
    }

    /// The `<-` statements (wires onto extern ports).
    pub fn extern_wires(&self) -> impl Iterator<Item = &WireDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Wire(w) => Some(w),
            _ => None,
        })
    }

    /// The `<-` statements with an expression RHS (desugared by
    /// [`Module::desugar`]).
    pub fn expr_wires(&self) -> impl Iterator<Item = &ExprWireDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::ExprWire(w) => Some(w),
            _ => None,
        })
    }

    /// The named signals (`<slug> = <expr>`).
    pub fn signals(&self) -> impl Iterator<Item = &SignalDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Signal(x) => Some(x),
            _ => None,
        })
    }

    /// The `=` port statements (`Def=` writes on extern ports).
    pub fn sets(&self) -> impl Iterator<Item = &SetDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Set(s) => Some(s),
            _ => None,
        })
    }

    /// The attribute assignments on externs.
    pub fn attrs(&self) -> impl Iterator<Item = &AttrDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Attr(a) => Some(a),
            _ => None,
        })
    }

    pub fn tiles_sets(&self) -> impl Iterator<Item = &TilesDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Tiles(t) => Some(t),
            _ => None,
        })
    }

    pub fn schedules(&self) -> impl Iterator<Item = &ScheduleDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Schedule(s) => Some(s),
            _ => None,
        })
    }

    pub fn mood_sets(&self) -> impl Iterator<Item = &MoodsDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Moods(m) => Some(m),
            _ => None,
        })
    }

    pub fn moods_claims(&self) -> impl Iterator<Item = &MoodsClaim> {
        self.items.iter().filter_map(|i| match i {
            Item::MoodsClaim(c) => Some(c),
            _ => None,
        })
    }

    pub fn members_claims(&self) -> impl Iterator<Item = &MembersClaim> {
        self.items.iter().filter_map(|i| match i {
            Item::MembersClaim(c) => Some(c),
            _ => None,
        })
    }

    pub fn schedule_claims(&self) -> impl Iterator<Item = &ScheduleClaim> {
        self.items.iter().filter_map(|i| match i {
            Item::ScheduleClaim(c) => Some(c),
            _ => None,
        })
    }

    pub fn tiles_claims(&self) -> impl Iterator<Item = &TilesClaim> {
        self.items.iter().filter_map(|i| match i {
            Item::TilesClaim(c) => Some(c),
            _ => None,
        })
    }

    pub fn rule_decls(&self) -> impl Iterator<Item = &RuleDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Rule(r) => Some(r),
            _ => None,
        })
    }

    pub fn access_decls(&self) -> impl Iterator<Item = &AccessDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Access(a) => Some(a),
            _ => None,
        })
    }

    pub fn access_claims(&self) -> impl Iterator<Item = &AccessClaim> {
        self.items.iter().filter_map(|i| match i {
            Item::AccessClaim(c) => Some(c),
            _ => None,
        })
    }

    pub fn lets(&self) -> impl Iterator<Item = &LetDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Let(l) => Some(l),
            _ => None,
        })
    }

    pub fn removed(&self) -> impl Iterator<Item = &RemovedDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Removed(r) => Some(r),
            _ => None,
        })
    }

    pub fn moved(&self) -> impl Iterator<Item = &MovedDecl> {
        self.items.iter().filter_map(|i| match i {
            Item::Moved(m) => Some(m),
            _ => None,
        })
    }

    /// Every wire in the module as `(source, sink)`, in source order: a
    /// block's wire bindings sink into the block itself; `<-` statements
    /// sink onto extern ports.
    pub fn wire_pairs(&self) -> Vec<(PortRef, PortRef)> {
        let mut out = Vec::new();
        for item in &self.items {
            match item {
                Item::Block(b) => {
                    for (port, src) in b.input_wires() {
                        out.push((
                            src.clone(),
                            PortRef {
                                slug: b.slug.clone(),
                                port: port.to_string(),
                            },
                        ));
                    }
                }
                Item::Wire(w) => out.push((w.from.clone(), w.to.clone())),
                _ => {}
            }
        }
        out
    }

    /// Resolve a value to the literal string that becomes `Def=`: literals
    /// resolve to themselves, unit values scale into their base unit
    /// (`1.5h` → `5400`), `Ref`s resolve through the module's `let`
    /// constants.
    pub fn resolve_value<'m>(&'m self, value: &'m Value) -> Result<Cow<'m, str>> {
        match value {
            Value::Ref(name) => match self.lets().find(|l| l.name == *name) {
                Some(l) if matches!(l.value, Value::Port(_)) => Err(Error::Compile(format!(
                    "`{name}` is an alias of `{}`, a port, not a value",
                    l.value
                ))),
                Some(l) => l
                    .value
                    .literal()
                    .ok_or_else(|| Error::Compile(format!("undeclared constant `{name}`"))),
                None => Err(Error::Compile(format!("undeclared constant `{name}`"))),
            },
            Value::File { path, text: None } => Err(Error::Compile(format!(
                "`file({})` was not loaded. Load the module from its `.loxl` files, \
                 which resolve the path relative to the `.loxl` file",
                quote(path)
            ))),
            other => other
                .literal()
                .ok_or_else(|| Error::Compile(format!("value `{other}` overflows its unit"))),
        }
    }

    /// [`Self::resolve_value`] for a value bound to `port` of a block of
    /// `block_type`: a suffixed value — written inline or through a `let`
    /// — scales into the port's documented unit, and a suffix that
    /// cannot mean what the port is in is refused; `on`/`off` becomes
    /// `true`/`false` on a text-boolean attribute. `slug` names the
    /// binding in the error.
    pub fn resolve_value_for<'m>(
        &'m self,
        value: &'m Value,
        block_type: &str,
        slug: &str,
        port: &str,
    ) -> Result<Cow<'m, str>> {
        let suffixed = match value {
            Value::Unit { number, unit } => Some((number, *unit)),
            Value::Ref(name) => {
                self.lets()
                    .find(|l| l.name == *name)
                    .and_then(|l| match &l.value {
                        Value::Unit { number, unit } => Some((number, *unit)),
                        _ => None,
                    })
            }
            _ => None,
        };
        // `on`/`off` on a text-boolean attribute (`Analog:` on VirtualIn)
        // is stored as `true`/`false`; everywhere else as `1`/`0`.
        let boolean = match value {
            Value::Bool(b) => Some(*b),
            Value::Ref(name) => self
                .lets()
                .find(|l| l.name == *name)
                .and_then(|l| match l.value {
                    Value::Bool(b) => Some(b),
                    _ => None,
                }),
            _ => None,
        };
        if let Some(b) = boolean
            && crate::connectors::bool_params(block_type).contains(&port)
        {
            return Ok(Cow::Borrowed(if b { "true" } else { "false" }));
        }
        // A choice (`Pulse: "sunset"`) is stored as its code.
        if let Some(choices) = crate::connectors::choice_values(block_type, port) {
            let word = self.resolve_value(value)?;
            return choices
                .iter()
                .find(|(w, _)| *w == word)
                .map(|(_, code)| Cow::Borrowed(*code))
                .ok_or_else(|| {
                    Error::Compile(format!(
                        "`{slug}.{port}`: `{word}` is not one of {}",
                        crate::connectors::choice_list(choices)
                    ))
                });
        }
        match suffixed {
            Some((number, unit)) => scale_for_port(number, unit, port_unit(block_type, port))
                .map(Cow::Owned)
                .map_err(|why| Error::Compile(format!("`{slug}.{port}`: {why}"))),
            None => self.resolve_value(value),
        }
    }

    /// Canonical text form. `parse(to_text(m)) == m`.
    pub fn to_text(&self) -> String {
        self.text_at(0)
    }

    /// [`Module::to_text`] for items indented `depth` tabs (a template
    /// body: 1); the indentation decides which calls fit on one line.
    fn text_at(&self, depth: usize) -> String {
        // Blank lines separate statement families; plain and expression
        // wires are one family (both read `sink <- …`).
        fn family(item: &Item) -> u8 {
            match item {
                Item::Extern(_) => 0,
                // A named signal declares a block, like a declaration.
                Item::Block(_) | Item::Signal(_) => 1,
                Item::Wire(_) | Item::ExprWire(_) => 2,
                Item::Set(_)
                | Item::Attr(_)
                | Item::TilesClaim(_)
                | Item::ScheduleClaim(_)
                | Item::MoodsClaim(_)
                | Item::MembersClaim(_)
                | Item::AccessClaim(_) => 3,
                Item::Let(_) => 4,
                Item::Removed(_) => 5,
                Item::Moved(_) => 6,
                Item::Template(_) => 7,
                Item::Instance(_) => 8,
                Item::Comment(_) => 9,
                // A `page` statement heads a placement section — the blank
                // line on both sides comes from the family change.
                Item::Page(_) => 10,
                // Not printed (skipped below).
                Item::FragmentEnd | Item::Owned(_) | Item::Gap => 10,
                Item::Test(_) => 11,
                Item::Tiles(_) => 12,
                Item::Access(_) => 13,
                Item::Schedule(_) => 14,
                Item::Moods(_) => 16,
                Item::Rule(_) => 15,
                Item::Defaults(_) => 17,
            }
        }
        let mut out = String::new();
        let mut prev: Option<u8> = None;
        // A multi-line item is visually dense: a blank line separates it
        // from its neighbors even when the kind does not change.
        let mut prev_multiline = false;
        let is_comment = |item: &Item| matches!(item, Item::Comment(_) | Item::Owned(_));
        let mut skip = 0;
        // The previous line was a whole-line comment: it stays right above
        // the statement it is about.
        let mut attached = false;
        // A blank line the source keeps below a comment.
        let mut gap = false;
        for (i, item) in self.items.iter().enumerate() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if matches!(item, Item::Gap) {
                gap = prev.is_some();
                continue;
            }
            if matches!(item, Item::FragmentEnd | Item::Owned(_)) {
                continue;
            }
            let mut disc = family(item);
            // A signal's `.title` stays on the line below the signal.
            if let Item::Attr(a) = item
                && a.attr == Attr::Title
                && i > 0
                && matches!(&self.items[i - 1], Item::Signal(x) if x.slug == a.slug)
            {
                disc = family(&self.items[i - 1]);
            }
            let mut text = String::new();
            skip = self.write_item(i, item, depth, &mut text);
            let mut multiline = text.trim_end_matches('\n').contains('\n');
            let mut comment = false;
            if matches!(item, Item::Comment(_))
                && let Some((j, next)) = self
                    .items
                    .iter()
                    .enumerate()
                    .skip(i + 1)
                    .find(|(_, x)| !is_comment(x))
                && !matches!(next, Item::FragmentEnd | Item::Gap)
            {
                comment = true;
                // Spaced like the statement below it.
                let mut next_text = String::new();
                self.write_item(j, next, depth, &mut next_text);
                disc = family(next);
                multiline = next_text.trim_end_matches('\n').contains('\n');
            }
            if gap || !attached && prev.is_some_and(|p| p != disc || prev_multiline || multiline) {
                out.push('\n');
            }
            gap = false;
            out.push_str(&text);
            prev = Some(disc);
            prev_multiline = multiline;
            attached = comment;
        }
        out
    }

    /// Writes one item in canonical form (the body of [`Module::to_text`]),
    /// indented `depth` tabs by the caller. `i` is its index in
    /// `self.items`. Returns how many following items a bulk line
    /// absorbed.
    fn write_item(&self, i: usize, item: &Item, depth: usize, out: &mut String) -> usize {
        let mut skip = 0;
        match item {
            Item::FragmentEnd | Item::Owned(_) | Item::Gap => {}
            Item::Extern(e) => {
                let mut args = e.matcher_args();
                args.extend(e.args.iter().cloned());
                write_call(
                    &format!("extern {} = {}", e.slug, e.block_type),
                    None,
                    &args,
                    &e.comment,
                    &e.close_comment,
                    depth,
                    out,
                );
            }
            Item::Block(b) | Item::Instance(b) => {
                write_call(
                    &format!("{} = {}", b.slug, b.block_type),
                    b.title.as_deref(),
                    &b.args,
                    &b.comment,
                    &b.close_comment,
                    depth,
                    out,
                );
            }
            Item::Defaults(d) => {
                write_call(
                    &format!("defaults {}", d.block_type),
                    None,
                    &d.args,
                    &d.comment,
                    &d.close_comment,
                    depth,
                    out,
                );
            }
            Item::Wire(w) => {
                out.push_str(&format!("{} <- {}{}\n", w.to, w.from, tail(&w.comment)));
            }
            Item::ExprWire(w) => {
                out.push_str(&expr_lines(
                    &format!("{} <- ", w.to),
                    &w.expr,
                    depth,
                    "",
                    &w.comment,
                ));
            }
            Item::Signal(x) => {
                out.push_str(&expr_lines(
                    &format!("{} = ", x.slug),
                    &x.expr,
                    depth,
                    "",
                    &x.comment,
                ));
            }
            // The statements of one bulk line go back to that line.
            Item::Set(SetDecl {
                bulk: Some(line),
                target,
                value,
                comment,
            }) => {
                let slugs = bulk_run(&self.items[i..], *line, |x| match x {
                    Item::Set(s) if s.target.port == target.port && s.value == *value => {
                        Some((s.bulk, s.target.slug.as_str()))
                    }
                    _ => None,
                });
                skip = slugs.len() - 1;
                out.push_str(&format!(
                    "({}).{} = {value}{}\n",
                    slugs.join(", "),
                    target.port,
                    tail(comment)
                ));
            }
            Item::Attr(AttrDecl {
                bulk: Some(line),
                attr,
                value,
                comment,
                ..
            }) => {
                let slugs = bulk_run(&self.items[i..], *line, |x| match x {
                    Item::Attr(a) if a.attr == *attr && a.value == *value => {
                        Some((a.bulk, a.slug.as_str()))
                    }
                    _ => None,
                });
                skip = slugs.len() - 1;
                out.push_str(&format!(
                    "({}).{attr} = {value}{}\n",
                    slugs.join(", "),
                    tail(comment)
                ));
            }
            Item::Set(s) => {
                out.push_str(&format!("{} = {}{}\n", s.target, s.value, tail(&s.comment)));
            }
            Item::Attr(a) => {
                out.push_str(&format!("{a}{}\n", tail(&a.comment)));
            }
            Item::Let(l) => {
                out.push_str(&format!(
                    "let {} = {}{}\n",
                    l.name,
                    l.value,
                    tail(&l.comment)
                ));
            }
            Item::Removed(r) => {
                out.push_str(&format!("removed {}{}\n", r.slug, tail(&r.comment)));
            }
            Item::Moved(m) => {
                out.push_str(&format!(
                    "moved {} -> {}{}\n",
                    m.from,
                    m.to,
                    tail(&m.comment)
                ));
            }
            Item::Template(t) => write_template(t, depth, out),
            Item::Page(p) => {
                let mut args = Vec::new();
                if let Some(w) = &p.was {
                    args.push(format!("was: {}", quote(w)));
                }
                if let Some(r) = &p.room {
                    args.push(format!("room: {}", quote(r)));
                }
                if let Some(c) = &p.category {
                    args.push(format!("category: {}", quote(c)));
                }
                let args = if args.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", args.join(", "))
                };
                out.push_str(&format!(
                    "page {}{args}{}\n",
                    quote(&p.title),
                    tail(&p.comment)
                ));
            }
            Item::Test(t) => {
                out.push_str(&format!("test {}{}\n", quote(&t.name), tail(&t.comment)));
                for stmt in &t.body {
                    out.push_str(&format!("\t{stmt}\n"));
                }
                out.push_str(&format!("end{}\n", tail(&t.end_comment)));
            }
            Item::Tiles(t) => write_tiles(t, depth, out),
            Item::TilesClaim(c) => {
                out.push_str(&format!("{c}{}\n", tail(&c.comment)));
            }
            Item::AccessClaim(c) => {
                out.push_str(&format!("{c}{}\n", tail(&c.comment)));
            }
            Item::Access(a) => {
                out.push_str(&format!(
                    "{} {}{}\n",
                    a.right.keyword(),
                    a.name,
                    tail(&a.comment)
                ));
                for stmt in &a.body {
                    match stmt {
                        AccessItem::Grant(g) => {
                            out.push_str(&format!("\t{g}{}\n", tail(&g.comment)));
                        }
                        AccessItem::Comment(text) => out.push_str(&format!("\t#{text}\n")),
                    }
                }
                out.push_str(&format!("end{}\n", tail(&a.end_comment)));
            }
            Item::Schedule(t) => {
                out.push_str(&format!("schedule {}{}\n", t.name, tail(&t.comment)));
                for stmt in &t.body {
                    match stmt {
                        ScheduleItem::Line(l) => out.push_str(&format!("\t{l}\n")),
                        ScheduleItem::Comment(text) => out.push_str(&format!("\t#{text}\n")),
                    }
                }
                out.push_str(&format!("end{}\n", tail(&t.end_comment)));
            }
            Item::ScheduleClaim(c) => {
                out.push_str(&format!("{c}{}\n", tail(&c.comment)));
            }
            Item::Moods(t) => {
                out.push_str(&format!("moods {}{}\n", t.name, tail(&t.comment)));
                for stmt in &t.body {
                    match stmt {
                        MoodsItem::Mood(m) => out.push_str(&format!("\t{m}\n")),
                        MoodsItem::Comment(text) => out.push_str(&format!("\t#{text}\n")),
                    }
                }
                out.push_str(&format!("end{}\n", tail(&t.end_comment)));
            }
            Item::MoodsClaim(c) => {
                out.push_str(&format!("{c}{}\n", tail(&c.comment)));
            }
            Item::MembersClaim(c) => {
                out.push_str(&format!("{c}{}\n", tail(&c.comment)));
            }
            Item::Rule(r) => {
                let title = r.title.as_deref().map(|t| format!(" {}", quote(t)));
                out.push_str(&format!(
                    "rule {}{}{}\n",
                    r.slug,
                    title.unwrap_or_default(),
                    tail(&r.comment)
                ));
                for stmt in &r.body {
                    match stmt {
                        RuleItem::Stmt(st) => {
                            out.push_str(&format!("\t{}{}\n", st.kind, tail(&st.comment)));
                        }
                        RuleItem::Comment(text) => out.push_str(&format!("\t#{text}\n")),
                    }
                }
                out.push_str(&format!("end{}\n", tail(&r.end_comment)));
            }
            Item::Comment(text) => {
                out.push_str(&format!("#{text}\n"));
            }
        }
        skip
    }
}

/// ` #comment` for a trailing comment, empty without one.
fn tail(c: &Option<String>) -> String {
    c.as_ref().map(|t| format!(" #{t}")).unwrap_or_default()
}

/// The columns a tab counts for when [`write_call`] measures a line.
const TAB_WIDTH: usize = 4;

/// The longest line, indentation included, a call is joined into.
const MAX_LINE: usize = 100;

/// The most arguments (a label counts as one) a call joined onto one line has.
const MAX_INLINE_ARGS: usize = 3;

/// `<head>(…)`, at `depth` tabs (the caller indents). On one line when it has at most
/// three arguments (the label counts) or binds only short values, no comment inside the
/// argument list or after its `)`, and the line, indentation and trailing comment
/// included, fits in 100 columns; otherwise one argument per line.
fn write_call(
    head: &str,
    title: Option<&str>,
    args: &[ArgItem],
    comment: &Option<String>,
    close_comment: &Option<String>,
    depth: usize,
    out: &mut String,
) {
    if let Some(line) = inline_call(head, title, args, comment, close_comment, depth) {
        out.push_str(&line);
        out.push('\n');
        return;
    }
    out.push_str(&format!("{head}({}\n", tail(comment)));
    if let Some(t) = title {
        out.push_str(&format!("\t{},\n", quote(t)));
    }
    for arg in printed_args(args) {
        match arg {
            PrintedArg::Binding {
                port,
                expr: Some(e),
                comment,
                ..
            } => out.push_str(&expr_lines(&format!("\t{port}: "), e, depth, ",", comment)),
            PrintedArg::Binding {
                port,
                value,
                comment,
                ..
            } => out.push_str(&format!("\t{port}: {value},{}\n", tail(comment))),
            PrintedArg::Comment(text) => out.push_str(&format!("\t#{text}\n")),
        }
    }
    out.push_str(&format!("){}\n", tail(close_comment)));
}

/// One argument as printed: a port with several sources is one list.
enum PrintedArg<'a> {
    Binding {
        port: &'a str,
        value: String,
        /// The expression, when the binding is one: it may wrap.
        expr: Option<&'a Expr>,
        comment: &'a Option<String>,
        short: bool,
    },
    Comment(&'a str),
}

/// The arguments as printed. A port bound to several sources (a
/// repeated key, as `decompile` reads a fan-in) prints once, as a list
/// `In1: [a, b]`, where no source carries a comment.
fn printed_args(args: &[ArgItem]) -> Vec<PrintedArg<'_>> {
    let listable = |b: &Binding| {
        b.comment.is_none()
            && b.port.starts_with(|c: char| c.is_ascii_uppercase())
            && matches!(
                b.kind,
                BindingKind::Wire(_) | BindingKind::Expr(_) | BindingKind::Param(Value::Ref(_))
            )
    };
    let mut taken = vec![false; args.len()];
    let mut out = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        if taken[i] {
            continue;
        }
        let ArgItem::Binding(b) = arg else {
            let ArgItem::Comment(text) = arg else {
                unreachable!()
            };
            out.push(PrintedArg::Comment(text));
            continue;
        };
        let group: Vec<&Binding> = if listable(b) {
            args.iter()
                .enumerate()
                .skip(i + 1)
                .filter_map(|(j, a)| match a {
                    ArgItem::Binding(x) if x.port == b.port && listable(x) && !taken[j] => {
                        taken[j] = true;
                        Some(x)
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        if group.is_empty() {
            out.push(PrintedArg::Binding {
                port: &b.port,
                value: b.kind.to_string(),
                expr: match &b.kind {
                    BindingKind::Expr(e) => Some(e),
                    _ => None,
                },
                comment: &b.comment,
                short: is_short(&b.kind),
            });
        } else {
            let sources: Vec<String> = std::iter::once(b)
                .chain(group)
                .map(|x| x.kind.to_string())
                .collect();
            out.push(PrintedArg::Binding {
                port: &b.port,
                value: format!("[{}]", sources.join(", ")),
                expr: None,
                comment: &b.comment,
                short: false,
            });
        }
    }
    out
}

/// A statement whose value is an expression, wrapped when it runs past
/// the line limit: the top-level `and`/`or` chain breaks before each
/// operator, one level deeper than `prefix`'s line. `prefix` starts
/// with the line's own tabs (the caller adds `depth` more); `suffix`
/// follows the expression (`,` in an argument list), the comment the
/// last line.
fn expr_lines(
    prefix: &str,
    e: &Expr,
    depth: usize,
    suffix: &str,
    comment: &Option<String>,
) -> String {
    let one = format!("{prefix}{e}{suffix}{}\n", tail(comment));
    let tabs = prefix.chars().take_while(|c| *c == '\t').count();
    let width = (depth + tabs) * TAB_WIDTH + one.trim_end().chars().count() - tabs;
    if width <= MAX_LINE {
        return one;
    }
    let (kw, pieces) = match e {
        Expr::Or(..) => ("or", e.chain()),
        Expr::And(..) => ("and", e.chain()),
        _ => return one,
    };
    let indent = "\t".repeat(tabs + 1);
    let mut out = format!("{prefix}{}\n", pieces[0]);
    let last = pieces.len() - 1;
    for (i, piece) in pieces.iter().enumerate().skip(1) {
        out.push_str(&format!("{indent}{kw} {piece}"));
        if i == last {
            out.push_str(suffix);
            out.push_str(&tail(comment));
        }
        out.push('\n');
    }
    out
}

/// The one-line form of a call (see [`write_call`]), when it qualifies.
fn inline_call(
    head: &str,
    title: Option<&str>,
    args: &[ArgItem],
    comment: &Option<String>,
    close_comment: &Option<String>,
    depth: usize,
) -> Option<String> {
    let mut parts: Vec<String> = title.map(quote).into_iter().collect();
    let mut short = true;
    for arg in printed_args(args) {
        match arg {
            PrintedArg::Binding {
                port,
                value,
                comment: None,
                short: s,
                ..
            } => {
                parts.push(format!("{port}: {value}"));
                short &= s;
            }
            _ => return None,
        }
    }
    if (parts.len() > MAX_INLINE_ARGS && !short) || close_comment.is_some() {
        return None;
    }
    let line = format!("{head}({}){}", parts.join(", "), tail(comment));
    let width = depth * TAB_WIDTH + line.chars().count();
    // A call without arguments stays on one line whatever its length.
    (parts.is_empty() || width <= MAX_LINE).then_some(line)
}

/// A value a long call may still hold on one line: a number, a unit value, a time
/// or `on`/`off`. Names, text, wires and expressions need a line each to be read.
fn is_short(kind: &BindingKind) -> bool {
    matches!(
        kind,
        BindingKind::Param(
            Value::Number(_) | Value::Unit { .. } | Value::Clock(_) | Value::Bool(_)
        )
    )
}

/// Canonical text of a template: its head, the body indented one level, `end`.
fn write_template(t: &TemplateDecl, depth: usize, out: &mut String) {
    let params = t
        .params
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let outputs = if t.outputs.is_empty() {
        t.primary
            .as_ref()
            .map_or(String::new(), |p| format!(" -> {p}"))
    } else {
        format!(
            " -> ({})",
            t.outputs
                .iter()
                .map(|o| o.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    out.push_str(&format!(
        "template {}({params}){outputs}{}\n",
        t.name,
        tail(&t.comment)
    ));
    // The body is a module in miniature — reuse its
    // canonical form, indented one level.
    let body = Module {
        items: t.body.clone(),
    }
    .text_at(depth + 1);
    for line in body.lines() {
        if !line.is_empty() {
            out.push('\t');
            out.push_str(line);
        }
        out.push('\n');
    }
    out.push_str(&format!("end{}\n", tail(&t.end_comment)));
}

/// Canonical text of a `tiles` set: one `tile` call per tile, then `end`.
fn write_tiles(t: &TilesDecl, depth: usize, out: &mut String) {
    out.push_str(&format!("tiles {}{}\n", t.name, tail(&t.comment)));
    for stmt in &t.body {
        match stmt {
            TilesItem::Tile(tile) => {
                let mut call = String::new();
                write_call(
                    &format!("tile {}", tile.index),
                    None,
                    &tile.args,
                    &tile.comment,
                    &tile.close_comment,
                    depth + 1,
                    &mut call,
                );
                for line in call.lines() {
                    out.push_str(&format!("\t{line}\n"));
                }
            }
            TilesItem::Comment(text) => out.push_str(&format!("\t#{text}\n")),
        }
    }
    out.push_str(&format!("end{}\n", tail(&t.end_comment)));
}

pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The slugs of the bulk statement (#199) that starts `items`: the run of
/// statements carrying its line and the same setting and value.
fn bulk_run<'a>(
    items: &'a [Item],
    line: usize,
    member: impl Fn(&'a Item) -> Option<(Option<usize>, &'a str)>,
) -> Vec<&'a str> {
    items
        .iter()
        .map_while(|x| member(x).filter(|(l, _)| *l == Some(line)).map(|(_, s)| s))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divide_exact_terminates_or_refuses() {
        assert_eq!(divide_exact("7200", 60).as_deref(), Some("120"));
        assert_eq!(divide_exact("90", 60).as_deref(), Some("1.5"));
        assert_eq!(divide_exact("7.5", 60).as_deref(), Some("0.125"));
        assert_eq!(divide_exact("-1800", 60).as_deref(), Some("-30"));
        assert_eq!(divide_exact("0.25", 60), None);
        assert_eq!(divide_exact("10", 60), None);
        assert_eq!(divide_exact("0", 60).as_deref(), Some("0"));
    }

    #[test]
    fn suffixes_scale_into_the_documented_unit() {
        let seconds = Some(PortUnit::Seconds);
        let minutes = Some(PortUnit::Minutes);
        assert_eq!(scale_for_port("1.5", Unit::H, seconds).unwrap(), "5400");
        assert_eq!(scale_for_port("2", Unit::H, minutes).unwrap(), "120");
        assert_eq!(scale_for_port("90", Unit::S, minutes).unwrap(), "1.5");
        assert_eq!(scale_for_port("-30", Unit::Min, minutes).unwrap(), "-30");
        let err = scale_for_port("10", Unit::S, minutes).unwrap_err();
        assert!(err.contains("exact number of minutes"), "{err}");
        let ms = Some(PortUnit::Milliseconds);
        assert_eq!(scale_for_port("4", Unit::S, ms).unwrap(), "4000");
        assert_eq!(scale_for_port("250", Unit::Ms, ms).unwrap(), "250");
        assert_eq!(scale_for_port("1.5", Unit::Min, ms).unwrap(), "90000");
        assert_eq!(
            duration_value("VirtualHttpIn", "Timeout", "4000"),
            Some(Value::Unit {
                number: "4".into(),
                unit: Unit::S
            })
        );
        assert_eq!(
            duration_value("VirtualHttpIn", "Timeout", "250"),
            Some(Value::Unit {
                number: "250".into(),
                unit: Unit::Ms
            })
        );

        assert_eq!(
            scale_for_port("70", Unit::Pct, Some(PortUnit::Percent)).unwrap(),
            "70"
        );
        assert_eq!(
            scale_for_port("2700", Unit::K, Some(PortUnit::Kelvin)).unwrap(),
            "2700"
        );
        let err = scale_for_port("70", Unit::Pct, seconds).unwrap_err();
        assert!(err.contains("documented in seconds"), "{err}");
        let err = scale_for_port("5", Unit::S, Some(PortUnit::Percent)).unwrap_err();
        assert!(err.contains("`5s` does not fit"), "{err}");
        assert!(scale_for_port("5", Unit::S, Some(PortUnit::Degrees)).is_err());
        assert_eq!(
            scale_for_port("180", Unit::Deg, Some(PortUnit::Degrees)).unwrap(),
            "180"
        );
        let err = scale_for_port("180", Unit::Deg, seconds).unwrap_err();
        assert!(err.contains("`180°` does not fit"), "{err}");
        assert!(scale_for_port("5", Unit::Pct, Some(PortUnit::Other("mm"))).is_err());

        // Undocumented ports keep the default reading.
        assert_eq!(scale_for_port("45", Unit::Min, None).unwrap(), "2700");
        assert_eq!(scale_for_port("80", Unit::Pct, None).unwrap(), "80");
    }
}
