//! What changed outside of this web UI, in git, in Loxone Config or in the
//! app, and what becomes of it.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use loxone_config::access::{AccessChange, Change, Subject};
use loxone_config::logic::{ArgItem, BindingKind, Item, Module, RuleMerge, Value};
use loxone_config::{LoxoneDoc, Project, archive, diff, port_names};
use serde::Serialize;

use super::moods;
use super::save;
use super::upstream::{self, Choices, Clash, Side};
use super::workspace::{Compiled, Draft, Workspace};
use crate::config_push::{self, APP_CHANGES_FILE, MergeOptions, Miniserver};
use crate::custom_changes;
use crate::logic::{self, Logic};

/// The result of a look, for the pages.
#[derive(Default, Clone, Serialize)]
pub struct Outside {
    /// When, unix seconds
    pub checked: Option<i64>,
    /// What stops a save and cannot be settled here
    pub blocked: Vec<String>,
    /// What came in from git
    pub brought: Vec<String>,
    /// Files the draft and somebody else changed in the same place
    pub files: Vec<Clash>,
    /// Changed in the app, which a save would delete
    pub app: Vec<AppChange>,
    /// Changed on the Miniserver: the project can take these over as they are
    pub changes: Vec<String>,
    /// Changed on the Miniserver, where the source says something else
    pub conflicts: Vec<Conflict>,
    /// The program comes from another version of Loxone Config
    pub version: Option<NewVersion>,
    /// The changes touch doors, alarms and the like
    pub careful: bool,
    /// Why it may not be everything
    pub warning: Option<String>,
    /// Why the look did not work
    pub error: Option<String>,
    #[serde(skip)]
    live: Option<Arc<Live>>,
}

/// A version of Loxone Config that the project does not know yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewVersion {
    pub from: String,
    pub to: String,
    /// lox knows the blocks of this version
    pub tested: bool,
    /// As the program has it
    #[serde(skip)]
    raw: String,
}

impl NewVersion {
    fn of(project: &Project, live: &LoxoneDoc) -> Result<Option<NewVersion>> {
        let pinned = config_push::load_lock(project)?.target.config_version;
        let (Some(from), Some(to)) = (pinned, live.config_version()) else {
            return Ok(None);
        };
        Ok((from != to).then(|| NewVersion {
            from: dotted(&from),
            to: dotted(&to),
            tested: live.block_version().is_some_and(|v| {
                loxone_config::connectors::VERIFIED_BLOCK_VERSIONS.contains(&v.as_str())
            }),
            raw: to,
        }))
    }
}

/// `17031112` as Loxone Config shows it: 17.3.11.12.
fn dotted(version: &str) -> String {
    match version.parse::<u32>() {
        Ok(n) if version.len() == 8 => format!(
            "{}.{}.{}.{}",
            n / 1_000_000,
            n / 10_000 % 100,
            n / 100 % 100,
            n % 100
        ),
        _ => version.to_string(),
    }
}

/// Something changed in the app.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppChange {
    pub title: String,
    /// Each starts with `+`, `-` or `~`
    pub lines: Vec<String>,
    /// The next save can keep it
    pub can_take: bool,
}

/// One object that the Miniserver and the source disagree about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conflict {
    pub uuid: String,
    pub title: String,
    pub lines: Vec<String>,
    /// What changed about a light's moods
    pub moods: Vec<moods::MoodChange>,
    /// The source can be made to say the same
    pub can_take: bool,
}

impl Outside {
    /// Whether a save can go ahead.
    pub fn settled(&self) -> bool {
        self.blocked.is_empty()
            && self.files.is_empty()
            && self.app.is_empty()
            && self.changes.is_empty()
            && self.conflicts.is_empty()
            && self.version.is_none()
    }

    /// Whether only changes from the app are open, and a save can keep them.
    pub fn app_can_go(&self) -> bool {
        let rest = Outside {
            app: Vec::new(),
            ..self.clone()
        };
        rest.settled() && self.error.is_none() && self.app.iter().all(|c| c.can_take)
    }

    /// Whether the app has the same changes as at another look.
    pub fn same_app(&self, other: &Outside) -> bool {
        let files = |o: &Outside| {
            let mut f = o.live.as_ref().map(|l| l.custom.clone());
            f.iter_mut().for_each(|f| f.sort());
            f
        };
        files(self) == files(other)
    }

    /// With everything settled but what the app changed.
    pub fn done(&self, warning: Option<String>) -> Outside {
        Outside {
            checked: self.checked,
            warning,
            app: self.app.clone(),
            live: self.live.clone(),
            ..Outside::default()
        }
    }

    /// After a save, which settles everything.
    pub fn settled_by_save(&self) -> Outside {
        Outside {
            checked: self.checked,
            warning: self.warning.clone(),
            brought: self.brought.clone(),
            ..Outside::default()
        }
    }

    /// The Miniserver, without downloading the same again.
    pub fn reuse<'a>(&self, ms: &'a dyn Miniserver) -> Reuse<'a> {
        let first = self.live.as_ref().map(|l| (l.name.clone(), l.zip.clone()));
        Reuse {
            ms,
            first: RefCell::new(first),
        }
    }
}

// ── The Miniserver as it was ──────────────────────────────────────────────────

/// What a look saw on the Miniserver.
struct Live {
    serial: Option<String>,
    name: String,
    zip: Vec<u8>,
    custom: Vec<(String, Vec<u8>)>,
    rules_changed: Option<i64>,
}

/// A merge goes by what the person saw.
impl Miniserver for Live {
    fn serial(&self) -> Option<String> {
        self.serial.clone()
    }
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        bail!("not read")
    }
    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        Ok((self.name.clone(), self.zip.clone()))
    }
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(self.custom.clone())
    }
    fn upload(&self, _: &[u8]) -> Result<()> {
        bail!("a copy")
    }
    fn restart_program(&self) -> Result<()> {
        bail!("a copy")
    }
    fn wait_until_loaded(&self, _: &str) -> Result<()> {
        bail!("a copy")
    }
    fn reboot(&self) -> Result<()> {
        bail!("a copy")
    }
    fn wait_until_up(&self) -> Result<()> {
        bail!("a copy")
    }
    fn app_catalogue(&self) -> Result<Vec<u8>> {
        bail!("not read")
    }
    fn rules_changed(&self) -> Result<Option<i64>> {
        Ok(self.rules_changed)
    }
}

/// A Miniserver whose first download is at hand.
pub struct Reuse<'a> {
    ms: &'a dyn Miniserver,
    first: RefCell<Option<(String, Vec<u8>)>>,
}

impl Miniserver for Reuse<'_> {
    fn serial(&self) -> Option<String> {
        self.ms.serial()
    }
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        self.ms.live_users()
    }
    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        match self.first.take() {
            Some(got) => Ok(got),
            None => self.ms.download_newest(),
        }
    }
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        self.ms.custom_changes()
    }
    fn upload(&self, zip: &[u8]) -> Result<()> {
        self.ms.upload(zip)
    }
    fn restart_program(&self) -> Result<()> {
        self.ms.restart_program()
    }
    fn wait_until_loaded(&self, before: &str) -> Result<()> {
        self.ms.wait_until_loaded(before)
    }
    fn reboot(&self) -> Result<()> {
        self.ms.reboot()
    }
    fn wait_until_up(&self) -> Result<()> {
        self.ms.wait_until_up()
    }
    fn app_catalogue(&self) -> Result<Vec<u8>> {
        self.ms.app_catalogue()
    }
    fn rules_changed(&self) -> Result<Option<i64>> {
        self.ms.rules_changed()
    }
    fn program_starts(&self) -> Result<Vec<i64>> {
        self.ms.program_starts()
    }
}

// ── Looking ───────────────────────────────────────────────────────────────────

/// Look for changes from outside. Brings in those from git, so the draft may
/// come back changed: it belongs on top of them.
pub fn look(
    ms: &dyn Miniserver,
    project_file: &Path,
    draft: &Draft,
    choices: &Choices,
) -> Result<(Outside, Draft)> {
    let mut out = Outside {
        checked: Some(chrono::Utc::now().timestamp()),
        ..Outside::default()
    };
    let root = Project::load(project_file)?.root;
    out.warning = upstream::fetch(&root).err().map(|e| format!("{e:#}"));
    let program = Program {
        ms,
        got: OnceCell::new(),
    };
    let fitted = match upstream::bring_in(project_file, draft, choices, &|| {
        Ok(archive::extract_and_decompress(&program.get()?.2)?)
    }) {
        Ok(b) => {
            out.brought = b.commits;
            out.files = b.clashes;
            b.draft
        }
        Err(e) => {
            out.blocked.push(format!("{e:#}"));
            draft.clone()
        }
    };
    // from here on an error must not lose the draft
    if out.blocked.is_empty()
        && out.files.is_empty()
        && let Err(e) = look_at_miniserver(&program, project_file, &mut out)
    {
        out.error = Some(format!("{e:#}"));
    }
    Ok((out, fitted))
}

/// The Miniserver's program, downloaded once.
struct Program<'a> {
    ms: &'a dyn Miniserver,
    got: OnceCell<(Option<i64>, String, Vec<u8>)>,
}

impl Program<'_> {
    /// When its rules changed, its name, the ZIP.
    fn get(&self) -> Result<&(Option<i64>, String, Vec<u8>)> {
        if let Some(got) = self.got.get() {
            return Ok(got);
        }
        // the time first: a later change moves past it, and the save sees that
        let time = self.ms.rules_changed()?;
        let (name, zip) = self.ms.download_newest()?;
        Ok(self.got.get_or_init(|| (time, name, zip)))
    }
}

fn look_at_miniserver(program: &Program, project_file: &Path, out: &mut Outside) -> Result<()> {
    let ms = program.ms;
    let project = Project::load(project_file)?;
    let (time, name, zip) = program.get()?.clone();
    let live = Live {
        serial: ms.serial(),
        name,
        zip,
        custom: ms.custom_changes()?,
        rules_changed: time,
    };
    let xml = archive::extract_and_decompress(&live.zip)?;
    out.app = app_changes(&live.custom, &xml)?;
    compare(&project, project_file, &xml, out)?;
    if (out.settled() || out.app_can_go())
        && let Some(t) = time
        && config_push::rules_moved(ms, &project, &xml, t)?
    {
        out.changes.push(
            "The Miniserver says that its automatic rules changed. lox finds no difference.".into(),
        );
    }
    out.live = Some(Arc::new(live));
    Ok(())
}

/// What somebody changed in the app and no download has. Phone settings do
/// not count: a save keeps them.
fn app_changes(files: &[(String, Vec<u8>)], xml: &[u8]) -> Result<Vec<AppChange>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let live = LoxoneDoc::parse(xml)?;
    let mut folded = live.clone();
    let kept = custom_changes::fold_app_owned(&mut folded, files);
    let mut out: Vec<AppChange> = Vec::new();
    let mut last = None;
    for c in diff::diff(&live, &folded).access {
        let Some(line) = access_line(&c) else {
            continue;
        };
        if last != Some((c.subject, c.uuid.clone())) {
            let name = c.title.as_deref().unwrap_or(&c.uuid);
            out.push(AppChange {
                title: match c.subject {
                    Subject::Group => format!("Group {name}"),
                    Subject::User => format!("User {name}"),
                    _ => name.to_string(),
                },
                lines: Vec::new(),
                can_take: true,
            });
        }
        last = Some((c.subject, c.uuid.clone()));
        out.last_mut().expect("pushed").lines.push(line);
    }
    let rest = custom_changes::describe(files, Some(xml));
    let rest = rest
        .into_iter()
        .filter(|c| !kept.iter().any(|u| u.eq_ignore_ascii_case(&c.uuid)));
    out.extend(rest.map(|c| {
        let name = c.title.as_deref().unwrap_or(&c.uuid);
        let is_rule = c.block_type.as_deref() == Some("AutopilotRule");
        AppChange {
            title: match c.block_type.as_deref() {
                Some("AutopilotRule") => format!("Automatic rule {name}"),
                Some("LightController2") => format!("Light {name}"),
                Some("User") => format!("User {name}"),
                Some("UserGroup") => format!("Group {name}"),
                Some(t) => format!("{name} ({t})"),
                None => name.to_string(),
            },
            lines: vec![
                match (c.new, is_rule) {
                    (true, _) => "+ New",
                    (_, true) => "~ Changed or deleted",
                    _ => "~ Changed",
                }
                .to_string(),
            ],
            can_take: false,
        }
    }));
    Ok(out)
}

/// A change of a user or group, with its sign. `None` when nobody cares.
fn access_line(c: &AccessChange) -> Option<String> {
    let name = |t: &Option<String>| t.clone().unwrap_or("without a name".into());
    let (sign, text) = match &c.change {
        Change::LastEdit { .. } => return None,
        Change::Added => ('+', "New".to_string()),
        Change::Removed => ('-', "Deleted".into()),
        Change::Joined { group } => ('+', format!("Member of {}", name(&group.title))),
        Change::Left { group } => ('-', format!("Member of {}", name(&group.title))),
        Change::NfcTagAdded { name: n, .. } => ('+', format!("NFC tag {}", name(n))),
        Change::NfcTagRemoved { name: n, .. } => ('-', format!("NFC tag {}", name(n))),
        Change::AccessGranted { block, .. } => ('+', format!("May open {}", name(&block.title))),
        Change::AccessRevoked { block, .. } => ('-', format!("May open {}", name(&block.title))),
        other => {
            let text = other.describe();
            let first = text.chars().next()?.to_uppercase().to_string();
            ('~', first + &text[text.chars().next()?.len_utf8()..])
        }
    };
    Some(format!("{sign} {text}"))
}

// ── The Miniserver's program against the source ───────────────────────────────

/// What differs between two programs: each difference and the object it is on.
fn differences(a: &LoxoneDoc, b: &LoxoneDoc) -> BTreeMap<String, String> {
    let d = diff::diff(a, b);
    let mut out = BTreeMap::new();
    let mut add = |key: String, uuid: &str| out.insert(key, uuid.to_string());
    for o in d.added.iter().chain(&d.removed) {
        add(format!("object {}", o.uuid), &o.uuid);
    }
    for r in &d.renamed {
        add(format!("title {}", r.uuid), &r.uuid);
    }
    for p in &d.param_changes {
        add(
            format!("param {} {}", p.object_uuid, p.port_key),
            &p.object_uuid,
        );
    }
    for p in &d.placements {
        add(
            format!("place {} {}", p.object_uuid, p.attr),
            &p.object_uuid,
        );
    }
    if !d.wires_added.is_empty() || !d.wires_removed.is_empty() {
        let owners: BTreeMap<String, String> = [a, b]
            .iter()
            .flat_map(|doc| {
                doc.objects().into_iter().flat_map(|o| {
                    let ports = doc.element_at(&o.path).map(loxone_config::doc::ports);
                    ports
                        .into_iter()
                        .flatten()
                        .map(move |p| (p.uuid, o.uuid.clone()))
                })
            })
            .collect();
        let refs = outputs_of_refs(a, b);
        // by the input: a wire can come back by another way
        for w in d.wires_added.iter().chain(&d.wires_removed) {
            let to = refs.get(&w.to_port).unwrap_or(&w.to_port);
            let owner = owners.get(to).map_or("", |o| o);
            add(format!("wire {to}"), owner);
        }
    }
    out
}

/// The input of each `OutputRef` that feeds one port, and that port.
fn outputs_of_refs(a: &LoxoneDoc, b: &LoxoneDoc) -> BTreeMap<String, String> {
    let mut feeds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for w in a.wires().into_iter().chain(b.wires()) {
        feeds.entry(w.from_port).or_default().insert(w.to_port);
    }
    let mut out = BTreeMap::new();
    for doc in [a, b] {
        for o in doc.objects() {
            if o.block_type != "OutputRef" {
                continue;
            }
            let ports = (doc.element_at(&o.path)).map_or(Vec::new(), loxone_config::doc::ports);
            let port = |key: &str| ports.iter().find(|p| p.key == key).map(|p| &p.uuid);
            if let (Some(ai), Some(aq)) = (port("AI"), port("AQ"))
                && let Some(to) = feeds.get(aq).filter(|to| to.len() == 1)
            {
                out.insert(ai.clone(), to.first().expect("one").clone());
            }
        }
    }
    out
}

/// What the module files compile to on top of the Miniserver's program.
struct Meeting {
    base: LoxoneDoc,
    live: LoxoneDoc,
    /// What changed on the Miniserver
    theirs: BTreeMap<String, String>,
    version: Option<NewVersion>,
}

impl Meeting {
    fn new(project: &Project, xml: &[u8]) -> Result<Meeting> {
        let base = std::fs::read(&project.base)
            .with_context(|| format!("Cannot read the base {}", project.base.display()))?;
        let (base, live) = (LoxoneDoc::parse(&base)?, LoxoneDoc::parse(xml)?);
        Ok(Meeting {
            theirs: differences(&base, &live),
            version: NewVersion::of(project, &live)?,
            base,
            live,
        })
    }

    fn plan(
        &self,
        project: &Project,
        sources: &[(PathBuf, String)],
        source_wins: bool,
    ) -> Result<RuleMerge> {
        let version = self.version.as_ref().map(|v| v.raw.clone());
        config_push::plan_merge(
            project,
            sources,
            &self.base,
            &self.live,
            source_wins,
            version,
        )
    }

    /// What the source would change on the Miniserver.
    fn ours(
        &self,
        project: &Project,
        sources: &[(PathBuf, String)],
    ) -> Result<BTreeMap<String, String>> {
        let plan = self.plan(project, sources, true)?;
        Ok(differences(&self.live, &LoxoneDoc::parse(&plan.out)?))
    }

    /// The objects where that undoes what changed there.
    fn undone(&self, ours: &BTreeMap<String, String>) -> BTreeSet<String> {
        ours.iter()
            .filter(|(k, _)| self.theirs.contains_key(*k))
            .map(|(_, uuid)| uuid.clone())
            .collect()
    }

    /// The source, changed to say what the Miniserver says about `take`.
    /// `ours` is what it would change there as it is. An error when it cannot
    /// say that, or only together with something else.
    fn lift(
        &self,
        project: &Project,
        project_file: &Path,
        ours: &BTreeMap<String, String>,
        take: &BTreeSet<String>,
    ) -> Result<Workspace> {
        let mut ws = Workspace::open(project_file, &Draft::default())?;
        for uuid in take {
            lift(&mut ws, self, uuid)?;
        }
        let new = self.ours(project, &sources(project, &ws)?)?;
        for (key, uuid) in &new {
            if !ours.contains_key(key) || (take.contains(uuid) && self.theirs.contains_key(key)) {
                bail!("The source cannot say what the Miniserver does");
            }
        }
        Ok(ws)
    }
}

/// The module files with the edits of a workspace.
fn sources(project: &Project, ws: &Workspace) -> Result<Vec<(PathBuf, String)>> {
    let edited: BTreeMap<PathBuf, &String> = ws
        .files
        .iter()
        .map(|(n, text)| (ws.path(n), text))
        .collect();
    let mut all =
        loxone_config::cli::module_sources(&project.module).map_err(|e| anyhow!("{e}"))?;
    for (path, text) in &mut all {
        if let Some(new) = edited.get(path) {
            *text = (*new).clone();
        }
    }
    Ok(all)
}

/// Change the source of one object to what the Miniserver has.
fn lift(ws: &mut Workspace, m: &Meeting, uuid: &str) -> Result<()> {
    let compiled = ws.compile()?;
    let d = diff::diff(&m.base, &m.live);
    let params: Vec<_> = d
        .param_changes
        .iter()
        .filter(|p| p.object_uuid == uuid)
        .collect();
    let is_mood = |key: &str| key == "moods" || key.starts_with("mood ");
    if params.iter().any(|p| is_mood(&p.port_key)) {
        let edits = moods::edits_to(&compiled, &m.live, uuid)?;
        moods::edit(ws, &compiled, uuid, &edits)?;
    }
    let params: Vec<_> = params
        .into_iter()
        .filter(|p| !is_mood(&p.port_key))
        .collect();
    let title = d.renamed.iter().find(|r| r.uuid == uuid);
    if params.is_empty() && title.is_none() {
        return Ok(());
    }
    let slug = compiled
        .lock
        .objects
        .iter()
        .find(|(_, o)| o.uuid == uuid)
        .map(|(slug, _)| slug.clone())
        .context("The source does not define it")?;
    for (name, mut m) in ws.fragments()? {
        let Some(block) = m.items.iter_mut().find_map(|i| match i {
            Item::Block(b) if b.slug == slug => Some(b),
            _ => None,
        }) else {
            continue;
        };
        if let Some(r) = title {
            block.title = r.to.clone();
        }
        for p in params {
            let kind = block
                .args
                .iter_mut()
                .find_map(|a| match a {
                    ArgItem::Binding(b)
                        if port_names::key_or_raw(&block.block_type, &b.port) == p.port_key =>
                    {
                        Some(&mut b.kind)
                    }
                    _ => None,
                })
                .context("The source does not set it there")?;
            let (BindingKind::Param(old), Some(new)) = (&*kind, &p.to) else {
                bail!("The source does not set it to a value");
            };
            *kind = BindingKind::Param(value_like(old, new)?);
        }
        ws.files.insert(name, m.to_text());
        return Ok(());
    }
    bail!("The source makes it from a template")
}

/// A value written the way the old one is.
fn value_like(old: &Value, new: &str) -> Result<Value> {
    let text = match (old, new) {
        (Value::Bool(_), "0") => "off".to_string(),
        (Value::Bool(_), "1") => "on".to_string(),
        (Value::Number(_) | Value::Unit { .. }, n) if n.parse::<f64>().is_ok() => n.to_string(),
        (Value::Str(_), s) if !s.contains(['"', '\\', '\n', '\r']) => format!("\"{s}\""),
        _ => bail!("The source says it in another way"),
    };
    match Module::parse_fragment(&format!("x = And(A: {text})\n"))?
        .items
        .into_iter()
        .next()
    {
        Some(Item::Block(b)) => b.params().next().map(|(_, v)| v.clone()),
        _ => None,
    }
    .context("The source cannot say it")
}

fn compare(project: &Project, project_file: &Path, xml: &[u8], out: &mut Outside) -> Result<()> {
    let m = Meeting::new(project, xml)?;
    out.version = m.version.clone();
    // users and access alone: a save keeps them as they are
    if m.theirs.is_empty() && m.version.is_none() {
        return Ok(());
    }
    let ws = Workspace::open(project_file, &Draft::default())?;
    let ours = match m.ours(project, &sources(project, &ws)?) {
        Ok(ours) => ours,
        Err(e) => {
            out.blocked.push(format!(
                "Somebody changed the program of the Miniserver, and the source does not fit it anymore: {e:#}"
            ));
            BTreeMap::new()
        }
    };
    let undone = m.undone(&ours);
    let (before, after) = (
        Logic::parse(&m.base.to_bytes())?,
        Logic::parse(&m.live.to_bytes())?,
    );
    let kinds = logic::change_kinds(&before, &after);
    let label = |uuid: &str| {
        if after.blocks.contains_key(uuid) {
            after.label(uuid)
        } else {
            before.label(uuid)
        }
    };
    // a wire is about its end, whatever block its line is on
    let about = |l: &logic::DiffLine, uuid: &str| {
        l.block.as_deref() == Some(uuid)
            || (!uuid.is_empty() && l.text.contains(&format!("→ {}.", label(uuid))))
    };
    out.changes = kinds
        .rules
        .iter()
        .map(|r| {
            let what = if r.change == "added" { "new" } else { r.change };
            format!("Automatic rule {}: {what}", r.name)
        })
        .chain(kinds.access.iter().map(|l| plain(l)))
        .chain(
            kinds
                .other
                .iter()
                .filter(|l| !undone.iter().any(|u| about(l, u)))
                .map(|l| plain(&l.text)),
        )
        .collect();
    let lights = if undone.is_empty() {
        Vec::new()
    } else {
        let there = Compiled {
            base: m.base.clone(),
            doc: m.live.clone(),
            lock: config_push::load_lock(project)?,
        };
        moods::changes(&there, &Default::default())?.lights
    };
    for uuid in &undone {
        let moods = lights
            .iter()
            .find(|l| l.uuid == *uuid)
            .map_or(Vec::new(), |l| l.moods.clone());
        let label = label(uuid);
        let mut lines: Vec<String> = kinds
            .other
            .iter()
            .filter(|l| about(l, uuid))
            .filter(|l| moods.is_empty() || !l.text.contains(" · mood"))
            .map(|l| plain(&l.text).replacen(&format!("{label} · "), "", 1))
            .collect();
        if lines.is_empty() && moods.is_empty() {
            lines.push("Its connections changed".into());
        }
        let only = BTreeSet::from([uuid.clone()]);
        out.conflicts.push(Conflict {
            title: if uuid.is_empty() {
                "The wiring".into()
            } else {
                label
            },
            lines,
            moods,
            can_take: m.lift(project, project_file, &ours, &only).is_ok(),
            uuid: uuid.clone(),
        });
    }
    if out.changes.is_empty() && undone.is_empty() && out.blocked.is_empty() && m.version.is_none()
    {
        out.changes
            .push("Something that lox does not show in detail".into());
    }
    out.careful = out
        .changes
        .iter()
        .chain(out.conflicts.iter().map(|c| &c.title))
        .chain(out.conflicts.iter().flat_map(|c| &c.lines))
        .any(|t| careful(t));
    Ok(())
}

/// A line of `lox config diff` for everyone.
pub fn plain(line: &str) -> String {
    let line = line.trim();
    for (sign, word) in [
        ("+ block", "New:"),
        ("- block", "Removed:"),
        ("~ block", "Made again:"),
        ("~ rename", "Renamed:"),
        ("~ param", "Changed:"),
        ("+ wire", "Connected:"),
        ("- wire", "Disconnected:"),
        ("~ wire", "Connected again:"),
        ("+ ", "New:"),
        ("- ", "Removed:"),
        ("~ ", "Changed:"),
    ] {
        if let Some(rest) = line.strip_prefix(sign) {
            return format!("{word} {}", rest.trim());
        }
    }
    line.to_string()
}

/// Whether a change may be about safety: who gets in, alarms, the heating.
/// Asks once too often rather than once too seldom.
pub(super) fn careful(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "user",
        "group",
        "access",
        "code",
        "nfc",
        "tag ",
        "alarm",
        "smoke",
        "fire",
        "water",
        "leak",
        "door",
        "gate",
        "garage",
        "lock",
        "intercom",
        "heat",
        "boiler",
        "frost",
        "climate",
        "roomcontroller",
        "pump",
        "valve",
        "benutzer",
        "zutritt",
        "rauch",
        "brand",
        "feuer",
        "wasser",
        "tür",
        "tuer",
        "schloss",
        "sperre",
        "heiz",
        "kessel",
        "klima",
        "pumpe",
        "ventil",
    ];
    let text = text.to_lowercase();
    WORDS.iter().any(|w| text.contains(w))
        || text.split(|c: char| !c.is_alphanumeric()).any(|w| {
            // the outputs of the hardware are actors
            let machine = ["motor", "actor", "aktor", "monitor"];
            w.ends_with("tor") && !machine.iter().any(|m| w.ends_with(m))
        })
}

/// What between two programs may be about safety: it changes such a thing, or
/// has an effect on one. Moods of lights are not.
pub fn delicate(a: &LoxoneDoc, b: &LoxoneDoc) -> Result<Vec<String>> {
    use loxone_config::access::AccessModel;
    if a == b {
        return Ok(Vec::new());
    }
    let (old, new) = (Logic::parse(&a.to_bytes())?, Logic::parse(&b.to_bytes())?);
    let lines = logic::diff_logic(&old, &new);
    let mut out = Vec::new();
    if AccessModel::read(a) != AccessModel::read(b) {
        out.push("Users or who may open a door".to_string());
    }
    if house_settings(a) != house_settings(b) {
        out.push("Settings of the house or the Miniserver".to_string());
    }
    let rules = super::rules::differing(a, b);
    if out.is_empty() && rules.is_empty() && lines.iter().all(|l| l.block.is_none()) {
        out.push("Something that lox cannot name".to_string());
    }
    let about = |l: &Logic, uuid: &str| {
        l.blocks.get(uuid).is_some_and(|b| {
            let place = [&b.device, &b.page, &b.room];
            careful(&format!("{} {}", b.typ, b.title))
                || place.into_iter().flatten().any(|p| careful(p))
        })
    };
    let reaches = |x: &Logic, uuid: &str| {
        let down = x.trace(uuid, false, REACH);
        about(x, uuid) || down.iter().any(|n| about(x, &n.block))
    };
    // no wire leads from a rule to what it does
    for (_, title, acts) in &rules {
        let yes = careful(title)
            || acts.as_ref().is_none_or(|acts| {
                (acts.iter()).any(|t| careful(t) || reaches(&old, t) || reaches(&new, t))
            });
        if yes {
            out.push(format!("Automation \"{title}\""));
        }
    }
    for l in &lines {
        let yes = match &l.block {
            None => !l.text.starts_with(['=', '#']) && careful(&plain(&l.text)),
            Some(uuid) => {
                let light = [&old, &new].iter().any(|x| {
                    let b = x.blocks.get(uuid);
                    b.is_some_and(|b| b.typ == "LightController2")
                });
                let mood = light && l.text.contains(" · mood");
                // said above; its JSON has "eventGroups"
                let rule = l.text.contains(" · APC ") && rules.iter().any(|r| r.0 == *uuid);
                !mood
                    && !rule
                    && (careful(&plain(&l.text)) || reaches(&old, uuid) || reaches(&new, uuid))
            }
        };
        if yes {
            out.push(plain(&l.text));
        }
    }
    Ok(out)
}

/// The settings of the house and the Miniserver that source can change. A diff
/// does not show them.
pub fn house_settings(doc: &LoxoneDoc) -> Vec<Option<String>> {
    const SETTINGS: &[&str] = &[
        "Street",
        "Town",
        "PostCode",
        "Ctry",
        "Latitude",
        "Longitude",
        "SL",
        "Timezone",
        "Timeserver",
        "Currency",
        "AUE",
        "AUM",
        "UpdTime",
        "FwMode",
        "NoPwReset",
        "ExtVal",
        "CrashL",
        "Title",
    ];
    doc.objects()
        .iter()
        .filter(|o| ["Document", "LoxLIVE"].contains(&o.block_type.as_str()))
        .filter_map(|o| doc.element_at(&o.path))
        .flat_map(|el| SETTINGS.iter().map(|s| el.attr(s).map(String::from)))
        .collect()
}

/// How many wires further an effect is looked for.
const REACH: usize = 4;

// ── Settling ──────────────────────────────────────────────────────────────────

/// What [`settle`] did.
#[derive(Debug)]
pub struct Settled {
    /// The draft, on top of the new source
    pub draft: Draft,
    /// The next save overwrites these on the Miniserver
    pub kept: Vec<String>,
    pub warning: Option<String>,
}

/// Bring the project up to date with the Miniserver, as `lox config merge`
/// does. The Miniserver stays as it is.
pub fn settle(
    found: &Outside,
    project_file: &Path,
    draft: &Draft,
    choices: &Choices,
    confirmed: bool,
) -> Result<Settled> {
    let project = Project::load(project_file)?;
    let root = &project.root;
    let Some(live) = found.live.as_ref().filter(|_| {
        !found.changes.is_empty() || !found.conflicts.is_empty() || found.version.is_some()
    }) else {
        bail!("Nothing is open. Check again.");
    };
    if !found.blocked.is_empty() || !found.files.is_empty() {
        bail!("Something else has to be settled first.");
    }
    let mut take = BTreeSet::new();
    let mut kept = Vec::new();
    for c in &found.conflicts {
        match choices.get(&c.uuid) {
            Some(Side::Take) if c.can_take => drop(take.insert(c.uuid.clone())),
            Some(Side::Take) => bail!("lox cannot take over the change of {}.", c.title),
            Some(Side::Keep) => kept.push(c.title.clone()),
            None => bail!("Choose what happens with {}.", c.title),
        }
    }
    if (found.careful || !kept.is_empty() || found.version.is_some()) && !confirmed {
        bail!("This needs a confirmation.");
    }
    save::check_clean(root)?;

    let xml = archive::extract_and_decompress(&live.zip)?;
    let m = Meeting::new(&project, &xml)?;
    let mut ws = Workspace::open(project_file, &Draft::default())?;
    if !take.is_empty() {
        let ours = m.ours(&project, &sources(&project, &ws)?)?;
        ws = m.lift(&project, project_file, &ours, &take)?;
    }
    let files = sources(&project, &ws)?;
    let source_wins = !kept.is_empty() || m.plan(&project, &files, false).is_err();
    let plan = m.plan(&project, &files, source_wins)?;
    // nothing but what the person chose
    let undone = m.undone(&differences(&m.live, &LoxoneDoc::parse(&plan.out)?));
    if undone.iter().any(|u| choices.get(u) != Some(&Side::Keep)) {
        bail!("Something changed since the check. Check again.");
    }

    let mut texts: BTreeMap<PathBuf, String> = files.into_iter().collect();
    texts.extend(plan.files);
    let dir = super::source::module_dir(&project);
    let (fitted, clashes) = upstream::fit(draft, &Choices::new(), &|name| {
        let path = dir.join(name);
        // a merge leaves the C programs alone
        Ok(match texts.get(&path) {
            Some(text) => Some(text.clone()),
            None => upstream::read(&path)?,
        })
    })?;
    if let Some(c) = clashes.first() {
        bail!(
            "Your unsaved changes touch the same lines of {}. Discard them, or keep yours here.",
            c.name
        );
    }

    let undo = Backup::of(texts.keys().cloned().chain([
        project.lock.clone(),
        project_file.to_path_buf(),
        root.join(APP_CHANGES_FILE),
    ]))?;
    let merged = ws
        .draft()
        .files
        .iter()
        .try_for_each(|(name, e)| Ok(std::fs::write(ws.path(name), &e.after)?))
        .and_then(|()| {
            let opts = MergeOptions {
                project: root.clone(),
                dry_run: false,
                backup_dir: None,
                source_wins,
                accept_version: m.version.as_ref().map(|v| v.raw.clone()),
            };
            config_push::merge(&**live, &opts, true)
        });
    if let Err(e) = merged {
        undo.restore().context("Cannot put the source back")?;
        return Err(e);
    }
    let only_version = found.changes.is_empty() && found.conflicts.is_empty();
    let subject = match (kept.len(), take.len()) {
        _ if only_version => "Accept a new version of Loxone Config",
        (0, _) => "Take over changes from the Miniserver",
        (_, 0) => "Keep the source over changes on the Miniserver",
        _ => "Take over some changes from the Miniserver",
    };
    let new = [
        project.lock.clone(),
        project_file.to_path_buf(),
        root.join(APP_CHANGES_FILE),
    ];
    let warning = save::commit(root, &new, &format!("{subject}\n\nLox-Web: sync\n"))
        .context("The project is up to date, but not committed")
        .and_then(|()| save::publish(root))
        .err()
        .map(|e| format!("{e:#}"));
    Ok(Settled {
        draft: fitted,
        kept,
        warning,
    })
}

/// Files as they are.
struct Backup(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Backup {
    fn of(paths: impl Iterator<Item = PathBuf>) -> Result<Backup> {
        paths
            .map(|p| match std::fs::read(&p) {
                Ok(b) => Ok((p, Some(b))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((p, None)),
                Err(e) => Err(e).with_context(|| format!("Cannot read {}", p.display())),
            })
            .collect::<Result<_>>()
            .map(Backup)
    }

    fn restore(&self) -> Result<()> {
        for (path, bytes) in &self.0 {
            match bytes {
                Some(b) => std::fs::write(path, b)?,
                None if path.exists() => std::fs::remove_file(path)?,
                None => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_as_loxone_config_shows_them() {
        assert_eq!(dotted("17031112"), "17.3.11.12");
        assert_eq!(dotted("9030101"), "9030101");
    }

    #[test]
    fn a_relay_is_no_gate() {
        for yes in ["Garagentor", "Tor zu", "NfcCodeTouch", "Haustür"] {
            assert!(careful(yes), "{yes}");
        }
        for no in ["TreeActor Licht", "Aktor (Relais) 4", "Motor", "Küche"] {
            assert!(!careful(no), "{no}");
        }
    }
}
