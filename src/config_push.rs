//! `loxli config push`: deploy a Lox Logic project to the Miniserver. Each step stops the push when it fails:
//!
//! 1. Download the live config (kept under `backups/`); refuse to discard custom changes without a flag,
//!    and refuse when the rules changed in the app since the last verified push.
//! 2. Drift check: the live config must still match the project's base.
//! 3. Compile the module against the live download, keeping what the module does not own.
//! 4. Show what the push changes.
//! 5. Stage the upload: the live ZIP with the compiled `sps0.LoxCC`, catalogue and permissions.
//! 6. Upload it as `sps_new.zip` and restart the program (`--reboot`: the Miniserver).
//! 7. Download again and verify the Miniserver runs the compiled file.
//! 8. Move lock, out file and `base` to the verified state; record the rules' change time.
//!
//! With `--patched-from DOWNLOAD` the base is a byte patch of an earlier download.
//! [`sync`] checks, read-only, that source, lock and the live config agree.

use crate::app_catalogue::{self, StaleEntry};
use crate::config::Config;
use crate::custom_changes::{self, CustomChange, CustomFiles};
use crate::{ftp, logic};
use anyhow::{Context, Result, anyhow, bail};
use loxone_config::archive;
use loxone_config::logic::{CompileOptions, compile};
use loxone_config::{Lockfile, LoxoneDoc, Project};
use serde::Serialize;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a push needs from the Miniserver — a trait, so the whole flow also
/// runs against a fake in tests.
pub(crate) trait Miniserver {
    /// The serial from the connection settings, if known.
    fn serial(&self) -> Option<String>;
    /// Every user of the user management, with details.
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>>;
    /// The newest config ZIP on the Miniserver: its file name and bytes.
    fn download_newest(&self) -> Result<(String, Vec<u8>)>;
    /// The files of `/sys/custom` (name, LoxCC bytes): custom changes an
    /// upload would delete.
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>>;
    /// Upload a config ZIP as `/prog/sps_new.zip`.
    fn upload(&self, zip: &[u8]) -> Result<()>;
    /// Restart the program (PLC), which loads `sps_new.zip`.
    fn restart_program(&self) -> Result<()>;
    /// Return once the restarted program runs the upload: the newest program
    /// file is no longer `before` (loading renames `sps_new.zip`) and the PLC
    /// runs.
    fn wait_until_loaded(&self, before: &str) -> Result<()>;
    fn reboot(&self) -> Result<()>;
    /// Return once the Miniserver answers again after a reboot.
    fn wait_until_up(&self) -> Result<()>;
    /// The app catalogue the Miniserver serves (`/data/LoxApp3.json`).
    fn app_catalogue(&self) -> Result<Vec<u8>>;
    /// When the Automatic Designer's rules last changed (unix seconds);
    /// `None` without an Automatic Designer.
    fn rules_changed(&self) -> Result<Option<i64>>;
    /// When the program started, as far back as the system log goes (unix
    /// seconds).
    fn program_starts(&self) -> Result<Vec<i64>> {
        Ok(Vec::new())
    }
}

/// A program with the moods and automatic rules that the app changed, as if
/// Loxone Config had saved them.
pub(crate) struct Download {
    pub name: String,
    pub zip: Vec<u8>,
    /// The app's changes in it
    pub folded: CustomFiles,
    /// The app's other changes
    #[cfg_attr(not(feature = "web"), allow(dead_code))]
    pub rest: CustomFiles,
}

impl Download {
    pub(crate) fn new(name: String, raw: &[u8], custom: CustomFiles) -> Result<Download> {
        let xml = archive::extract_and_decompress(raw)
            .with_context(|| format!("Cannot extract the live config {name}"))?;
        let (new, folded) = custom_changes::with_program_changes(&xml, &custom)?;
        let zip = if new == xml {
            raw.to_vec()
        } else {
            archive::stage_upload_zip(raw, &new, crate::util::zip_now())?
        };
        let rest = custom.into_iter().filter(|f| !folded.contains(f)).collect();
        Ok(Download {
            name,
            zip,
            folded,
            rest,
        })
    }
}

/// A Miniserver that gives a [`Download`] first.
pub(crate) struct Seen<'a> {
    ms: &'a dyn Miniserver,
    first: RefCell<Option<(String, Vec<u8>)>>,
    folded: CustomFiles,
}

impl<'a> Seen<'a> {
    /// Download now.
    pub(crate) fn new(ms: &'a dyn Miniserver) -> Result<Seen<'a>> {
        // who may not read them gets told later, where it matters
        let custom = ms.custom_changes().unwrap_or_default();
        let (name, raw) = ms.download_newest()?;
        let d = Download::new(name, &raw, custom)?;
        Ok(Seen::again(ms, d.name, d.zip, d.folded))
    }

    pub(crate) fn again(
        ms: &'a dyn Miniserver,
        name: String,
        zip: Vec<u8>,
        folded: CustomFiles,
    ) -> Seen<'a> {
        Seen {
            ms,
            first: RefCell::new(Some((name, zip))),
            folded,
        }
    }

    pub(crate) fn nothing(ms: &'a dyn Miniserver) -> Seen<'a> {
        Seen {
            ms,
            first: RefCell::new(None),
            folded: Vec::new(),
        }
    }
}

impl Miniserver for Seen<'_> {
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
        let mut files = self.ms.custom_changes()?;
        for f in &self.folded {
            let Some(at) = files.iter().position(|g| g == f) else {
                bail!("Somebody changed something in the app just now. Try again.");
            };
            files.remove(at);
        }
        Ok(files)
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

/// The Miniserver of the connection settings: FTP for configs, HTTP for the
/// restart.
pub(crate) struct LiveMiniserver {
    cfg: Config,
}

impl LiveMiniserver {
    pub(crate) fn new(cfg: Config) -> Self {
        LiveMiniserver { cfg }
    }
}

impl Miniserver for LiveMiniserver {
    fn serial(&self) -> Option<String> {
        Some(self.cfg.serial.clone()).filter(|s| !s.is_empty())
    }

    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        use crate::usermgmt::{user, user_list};
        let lox = self.cfg.client()?;
        user_list(&lox)?
            .iter()
            .map(|u| user(&lox, &u.uuid))
            .collect()
    }

    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        let newest = ftp::list_backups(&self.cfg.connection())?
            .into_iter()
            .next()
            .context("No configs found on the Miniserver")?;
        let data = ftp::download_backup(&self.cfg.connection(), &newest.filename)?;
        Ok((newest.filename, data))
    }

    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(ftp::download_custom_changes(&self.cfg.connection())?)
    }

    fn upload(&self, zip: &[u8]) -> Result<()> {
        Ok(ftp::upload_config(&self.cfg.connection(), zip)?)
    }

    fn restart_program(&self) -> Result<()> {
        self.cfg.client()?.restart_program()?;
        Ok(())
    }

    fn wait_until_loaded(&self, before: &str) -> Result<()> {
        // House Miniserver, firmware 17.2: `PLC change` (6) at once, the
        // file loaded and renamed within a second, running (5) after 2.2 s.
        let deadline = Instant::now() + Duration::from_secs(60);
        let client = self.cfg.client()?;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let running = client
                .get_json("/jdev/sps/state")
                .is_ok_and(|v| v["LL"]["value"].as_str() == Some(PLC_RUNNING));
            if running
                && ftp::list_backups(&self.cfg.connection())
                    .is_ok_and(|b| b.first().is_some_and(|n| n.filename != before))
            {
                return Ok(());
            }
            if Instant::now() > deadline {
                bail!(
                    "The Miniserver did not load the upload within a minute (its newest \
                     program file is still {before}). Compare what it runs with \
                     `loxli config download --extract` and `loxli logic diff`, or push again with --reboot."
                );
            }
        }
    }

    fn reboot(&self) -> Result<()> {
        self.cfg.client()?.reboot()?;
        Ok(())
    }

    fn wait_until_up(&self) -> Result<()> {
        // The old program keeps answering for a moment after the reboot
        // request; that must not count as back.
        std::thread::sleep(Duration::from_secs(20));
        let deadline = Instant::now() + Duration::from_secs(300);
        let client = self.cfg.client()?;
        while client.get_text("/jdev/cfg/version").is_err() {
            if Instant::now() > deadline {
                bail!(
                    "The Miniserver did not answer within 5 minutes after the reboot. \
                     Check it, then compare what it runs with the compiled file \
                     (`loxli config download --extract`, `loxli logic diff`)."
                );
            }
            std::thread::sleep(Duration::from_secs(5));
        }
        // Let the program and FTP settle before downloading again.
        std::thread::sleep(Duration::from_secs(10));
        Ok(())
    }

    fn app_catalogue(&self) -> Result<Vec<u8>> {
        Ok(self.cfg.client()?.get_bytes("/data/LoxApp3.json")?)
    }

    fn rules_changed(&self) -> Result<Option<i64>> {
        crate::inventory::rules_changed(&mut self.cfg.client()?)
    }

    fn program_starts(&self) -> Result<Vec<i64>> {
        Ok(program_starts(&self.cfg.client()?.log()?))
    }
}

/// The `Program started` lines of the system log. The log has the house's
/// local time, read as this computer's.
fn program_starts(log: &str) -> Vec<i64> {
    log.lines()
        .filter_map(|l| {
            let (time, what) = l.split_once(';')?;
            what.starts_with("Program started").then_some(())?;
            let time = chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S%.f").ok()?;
            let time = time.and_local_timezone(chrono::Local).earliest()?;
            Some(time.timestamp())
        })
        .collect()
}

/// A program start moves the rules' change time within seconds (2 s on
/// firmware 17.3).
const START_MOVES_TIME_SECS: i64 = 10;

/// Whether a moved change time comes from a restart alone: the program is the
/// base, the app changed no rules, and the time is that of a program start.
/// Anything that cannot be read counts as a change.
fn only_restarted(ms: &dyn Miniserver, project: &Project, live_xml: &[u8], changed: i64) -> bool {
    fs::read(&project.base).is_ok_and(|base| base == live_xml)
        && ms.custom_changes().is_ok_and(|files| {
            files.is_empty()
                || parse(live_xml).is_ok_and(|mut doc| {
                    custom_changes::fold_app_owned(&mut doc, &files).len() == files.len()
                })
        })
        && ms.program_starts().is_ok_and(|starts| {
            starts
                .iter()
                .any(|s| (0..=START_MOVES_TIME_SECS).contains(&(changed - s)))
        })
}

/// Whether the rules' change time says that they changed since the last
/// verified push.
pub(crate) fn rules_moved(
    ms: &dyn Miniserver,
    project: &Project,
    live_xml: &[u8],
    changed: i64,
) -> Result<bool> {
    Ok(recorded_app_changes(&project.root)?
        .is_some_and(|r| r != changed && !only_restarted(ms, project, live_xml, changed)))
}

/// `/jdev/sps/state` while the program runs (the Web Services list: 5 =
/// "PLC running").
pub(crate) const PLC_RUNNING: &str = "5";

/// The project file that holds the rules' change time after the last
/// verified push (unix seconds).
pub(crate) const APP_CHANGES_FILE: &str = "autopilot.changed";

pub(crate) struct PushOptions {
    /// The project directory (holds lox.toml).
    pub project: PathBuf,
    /// Upload and apply; without it the push ends after staging.
    pub force: bool,
    /// Apply by rebooting the Miniserver instead of restarting the program.
    pub reboot: bool,
    /// The download the (byte-patched) base was built from.
    pub patched_from: Option<PathBuf>,
    pub allow_removals: bool,
    pub accept_version: Option<String>,
    /// Where downloads and push artifacts go (default: `backups/` in the
    /// project).
    pub backup_dir: Option<PathBuf>,
    /// Upload even though the Miniserver holds custom changes, deleting them.
    pub discard_custom_changes: bool,
    /// Upload even though the rules changed since the last verified push.
    pub allow_app_changes: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct PushReport {
    /// `nothing-to-push`, `staged` or `pushed`
    pub outcome: &'static str,
    /// The live config before the push (extracted)
    pub live: PathBuf,
    /// Live differed from the base outside the logic, so the module was
    /// compiled against the live download
    pub rebased: bool,
    /// Users, groups and access rights that differ between the base and the
    /// live config; the push compiles against live, so they stay as they are
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept_as_live: Vec<String>,
    /// Logic changes from live to the compiled config
    pub changes: Vec<String>,
    /// Custom changes on the Miniserver that loading the upload deletes
    pub custom_changes_pending: Vec<CustomChange>,
    /// Custom changes that belong to the app (the push settings of
    /// registered phones), carried into the upload so that loading it keeps
    /// them
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_changes_kept: Vec<CustomChange>,
    /// Controls of the app whose entries the uploaded app catalogue gets:
    /// renamed, moved, deleted, hidden or new
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub app_catalogue_updated: Vec<StaleEntry>,
    /// Changes to controls of the app that the uploaded catalogue does not
    /// carry; the app shows them as before until Loxone Config saves
    pub app_catalogue_stale: Vec<StaleEntry>,
    /// After the push: whether the Miniserver serves a catalogue other than
    /// the uploaded one (`false`: the uploaded one)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_catalogue_rebuilt: Option<bool>,
    /// What the staged ZIP carries as `permissions.bin`: `unchanged`,
    /// `regenerated` (for the compiled access rights), `kept` (the live file,
    /// which Lox Logic does not reproduce) or `absent`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<&'static str>,
    /// The kept `permissions.bin` does not match the compiled access rights:
    /// users or groups gained or lost a block
    pub permissions_stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compiled: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged: Option<PathBuf>,
    /// The config downloaded after the push — the project's new base
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<PathBuf>,
    /// Users changed live that the program file does not hold: loading the
    /// upload deletes these changes
    pub user_changes_pending: Vec<crate::push_users::PendingUserChange>,
    /// The Automatic Designer's change time against the recorded one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_changes: Option<AppChanges>,
    /// After the push: compiling the module into the verified config gives it
    /// back byte for byte, so the lock moved with the base
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixpoint: Option<bool>,
}

/// When the rules last changed on the Miniserver, against the time recorded
/// after the last verified push. The time also moves on other program
/// writes, such as a password changed in the app.
#[derive(Debug, Serialize)]
pub(crate) struct AppChanges {
    /// Unix seconds, 0 = never
    pub changed: i64,
    /// Absent before the first verified push
    pub recorded: Option<i64>,
    /// `changed` is not the recorded time
    pub moved: bool,
}

/// Push, with its progress on stderr unless `quiet`.
pub(crate) fn push(ms: &dyn Miniserver, opts: &PushOptions, quiet: bool) -> Result<PushReport> {
    push_saying(ms, opts, &|msg| {
        if !quiet {
            eprintln!("{msg}");
        }
    })
}

/// Push, with its progress told to `say`.
pub(crate) fn push_saying(
    ms: &dyn Miniserver,
    opts: &PushOptions,
    say: &dyn Fn(&str),
) -> Result<PushReport> {
    let project_file = Project::find(&opts.project).ok_or_else(|| {
        anyhow!(
            "No lox.toml in {}. `loxli config push` deploys a Lox Logic project: see `loxli logic help`.",
            opts.project.display()
        )
    })?;
    let project = Project::load(&project_file)?;
    check_target(ms, &project, &project_file)?;
    let backups = opts
        .backup_dir
        .clone()
        .unwrap_or_else(|| project.root.join("backups"));
    prepare_backup_dir(&backups)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let file = |suffix: &str| backups.join(format!("{stamp}-{suffix}"));

    // 1. What the Miniserver runs now.
    say("Downloading the live config...");
    let (name, live_zip) = ms.download_newest()?;
    let live_xml = archive::extract_and_decompress(&live_zip)
        .with_context(|| format!("Cannot extract the live config {name}"))?;
    let live_path = file("pre-push.Loxone");
    fs::write(file("pre-push.zip"), &live_zip)?;
    fs::write(&live_path, &live_xml)?;

    let app_changes = check_app_changes(ms, opts, &project, &live_xml, say)?;

    // 2. Drift: nobody else may have changed the logic since the base.
    let mut kept_as_live = Vec::new();
    let (compile_base, rebased) = match &opts.patched_from {
        Some(source) => {
            let source_xml =
                fs::read(source).with_context(|| format!("Cannot read {}", source.display()))?;
            if source_xml != live_xml {
                bail!(
                    "The live config ({}) is no longer the download the patched base was \
                     built from ({}). Build the patch again from a fresh download.",
                    live_path.display(),
                    source.display()
                );
            }
            (fs::read(&project.base)?, false)
        }
        None => {
            let base_xml = fs::read(&project.base)
                .with_context(|| format!("Cannot read the base {}", project.base.display()))?;
            if base_xml != live_xml {
                let drift = loxone_config::diff::diff(&parse(&base_xml)?, &parse(&live_xml)?);
                if !drift.logic_is_empty() {
                    bail!(
                        "The live config changed since the base, saved from Loxone Config or \
                         the app: {}. Review it with `loxli logic diff {} {}`, update the module, \
                         and set the download as `base` in lox.toml.",
                        summary(&drift),
                        project.base.display(),
                        live_path.display()
                    );
                }
                say(
                    "The live config differs from the base outside the logic (users, layout, \
                     visualization or save noise); compiling against the live download keeps it.",
                );
                // Users and access rights belong to Loxone Config and the app:
                // whatever changed there since the base is kept, and named.
                kept_as_live = drift.access.iter().map(|c| c.to_string()).collect();
                if !kept_as_live.is_empty() {
                    say("Kept as live (users and access, base → live):");
                    for line in &kept_as_live {
                        say(&format!("  {line}"));
                    }
                }
            }
            let rebased = base_xml != live_xml;
            (live_xml.clone(), rebased)
        }
    };

    // 3. Compile, with a scratch lock: the project stays untouched until the
    // push is verified.
    let scratch_lock = file("push.lock.json");
    let mut lock = if project.lock.exists() {
        Lockfile::load(&project.lock)?
    } else {
        Lockfile::new()
    };
    let compiled_doc = compile_project(&project, &compile_base, &mut lock, opts)?;
    for slug in loxone_config::logic::unpaired_created(&compiled_doc, &lock) {
        say(&format!(
            "Note: `{slug}` is a Tree device the source created, not paired yet. Pair it with a \
             Tree search in Loxone Config; how the Miniserver runs a device it has not searched \
             for is untested."
        ));
    }
    let mut compiled = compiled_doc.to_bytes();
    lock.save(&scratch_lock)?;
    let (pending, kept_custom, seen) =
        check_custom_changes(ms, opts, &live_xml, &mut compiled, say)?;
    let compiled_path = file("push.Loxone");
    fs::write(&compiled_path, &compiled)?;

    // 4. What the push changes.
    let mut report = PushReport {
        outcome: "nothing-to-push",
        live: live_path,
        rebased,
        kept_as_live,
        changes: Vec::new(),
        custom_changes_pending: pending,
        custom_changes_kept: kept_custom,
        app_catalogue_updated: Vec::new(),
        app_catalogue_stale: Vec::new(),
        app_catalogue_rebuilt: None,
        permissions: None,
        permissions_stale: false,
        compiled: None,
        staged: None,
        verified: None,
        user_changes_pending: Vec::new(),
        app_changes,
        fixpoint: None,
    };
    if compiled == live_xml {
        say("Nothing to push: the Miniserver already runs the compiled module.");
        if opts.force {
            record_app_changes(ms, &project.root, say)?;
        }
        return Ok(report);
    }
    report.changes = change_lines(&live_xml, &compiled)?;
    say("Changes (live → compiled):");
    for line in &report.changes {
        say(&format!("  {line}"));
    }
    report.compiled = Some(compiled_path.clone());
    let (live_doc, compiled_doc) = (parse(&live_xml)?, parse(&compiled)?);
    let catalogue = match app_catalogue::update(&live_zip, &live_doc, &compiled_doc) {
        Ok(catalogue) => catalogue,
        Err(e) => {
            say(&format!(
                "Warning: cannot update the app catalogue of {name}, it stays as live: {e:#}"
            ));
            None
        }
    };
    if let Some(c) = &catalogue {
        report.app_catalogue_updated = c.updated.clone();
        report.app_catalogue_stale = c.stale.clone();
        let list = |entries: &[StaleEntry]| -> String {
            entries
                .iter()
                .map(|e| format!("\n  \"{}\": {}", e.app_name, e.change))
                .collect()
        };
        if !c.updated.is_empty() {
            say(&format!(
                "{}: updated for the controls of the app the push changes:{}",
                app_catalogue::MEMBER,
                list(&c.updated)
            ));
        }
        if !c.stale.is_empty() {
            say(&format!(
                "Note: {} does not carry these changes to controls of the app:{}\n\
                 The app shows them as before until Loxone Config saves the project.",
                app_catalogue::MEMBER,
                list(&c.stale)
            ));
        }
    }

    // 5. Stage exactly the compiled bytes, with the access table to match.
    let new_catalogue = catalogue.as_ref().and_then(|c| c.content.as_deref());
    let permissions = permissions_for(&live_zip, &live_doc, &compiled_doc, new_catalogue)?;
    report.permissions = Some(permissions.status);
    report.permissions_stale = permissions.stale;
    match (&permissions.content, &permissions.kept_because) {
        (Some(_), _) => say("permissions.bin: regenerated for the compiled access rights."),
        (None, Some(why)) if permissions.stale => eprintln!(
            "WARNING: permissions.bin stays as live ({why}), but the compiled config assigns \
             users and groups differently. After the push, check `loxli access perms <control>` \
             and the door itself."
        ),
        (None, Some(why)) => say(&format!(
            "permissions.bin: kept as live ({why}); the compiled config assigns users and \
             groups as live does."
        )),
        (None, None) => {}
    }
    let replace: Vec<(&str, &[u8])> = permissions
        .content
        .as_deref()
        .map(|c| (archive::PERMISSIONS_ENTRY, c))
        .into_iter()
        .chain(new_catalogue.map(|c| (app_catalogue::MEMBER, c)))
        .collect();
    let staged = archive::stage_upload_zip_replacing(
        &live_zip,
        &compiled,
        &replace,
        crate::util::zip_now(),
    )?;
    let staged_path = file("push.zip");
    fs::write(&staged_path, &staged)?;
    report.staged = Some(staged_path.clone());
    report.user_changes_pending = user_changes(ms, &compiled, opts, say)?;
    if !opts.force {
        report.outcome = "staged";
        say(&format!(
            "Staged {} (extracts to exactly {}). Run again with --force to upload it and \
             restart the program.",
            staged_path.display(),
            compiled_path.display()
        ));
        return Ok(report);
    }

    if !opts.discard_custom_changes {
        check_still(ms, seen)?;
    }

    // 6. Upload, then load it: a program restart, or a reboot.
    say(&format!("Uploading as {}...", ftp::CONFIG_UPLOAD_NAME));
    ms.upload(&staged)?;
    if opts.reboot {
        say("Rebooting the Miniserver...");
        ms.reboot()?;
        say("Waiting for the Miniserver to come back...");
        ms.wait_until_up()?;
    } else {
        say("Restarting the program...");
        ms.restart_program()?;
        ms.wait_until_loaded(&name)?;
    }

    // 7. Verify what it runs now.
    say("Downloading the config again to verify...");
    let (post_name, post_zip) = ms.download_newest()?;
    let post_xml = archive::extract_and_decompress(&post_zip)
        .with_context(|| format!("Cannot extract the config after the push ({post_name})"))?;
    let post_path = file("post-push.Loxone");
    fs::write(file("post-push.zip"), &post_zip)?;
    fs::write(&post_path, &post_xml)?;
    if post_xml != compiled {
        let d = loxone_config::diff::diff(&parse(&compiled)?, &parse(&post_xml)?);
        if !d.is_empty() {
            bail!(
                "The Miniserver does not run what was pushed: {} between {} and {}. \
                 The project was left unchanged.",
                summary(&d),
                compiled_path.display(),
                post_path.display()
            );
        }
        say(&format!(
            "Warning: {} matches the compiled config semantically, but not byte for byte.",
            post_path.display()
        ));
    }

    if let Some(c) = &catalogue
        && (c.content.is_some() || !c.stale.is_empty())
    {
        let uploaded = match &c.content {
            Some(new) => app_catalogue::parse(new)?,
            None => c.live.clone(),
        };
        report.app_catalogue_rebuilt =
            check_served_catalogue(ms, &uploaded, c.content.is_some(), say);
    }

    // 8. The verified state is the project's new base, with the lock of a
    // compile into it: the lock records the base it was compiled against.
    let mut next_lock = lock.clone();
    let fixpoint = compile_project(&project, &post_xml, &mut next_lock, opts)
        .is_ok_and(|doc| doc.to_bytes() == post_xml);
    if fixpoint {
        next_lock.save(&project.lock)
    } else {
        eprintln!(
            "Warning: compiling the module into {} does not give it back byte for byte. \
             Run `loxli logic compile` and review the result with `loxli logic diff`.",
            post_path.display()
        );
        fs::copy(&scratch_lock, &project.lock)
            .map(|_| ())
            .map_err(Into::into)
    }
    .with_context(|| format!("Cannot update {}", project.lock.display()))?;
    report.fixpoint = Some(fixpoint);
    fs::write(&project.out, &compiled)?;
    let src = fs::read_to_string(&project_file)?;
    fs::write(
        &project_file,
        set_base(&src, &project_path(&post_path, &project.root))?,
    )?;
    say("Verified. Reading when the rules last changed...");
    record_app_changes(ms, &project.root, say)?;
    say(&format!(
        "Pushed and verified. {} now points at {}; commit the lock, lox.toml and {APP_CHANGES_FILE}.",
        project_file.display(),
        post_path.display()
    ));
    report.outcome = "pushed";
    report.verified = Some(post_path);
    Ok(report)
}

pub(crate) struct MergeOptions {
    /// The project directory (holds lox.toml).
    pub project: PathBuf,
    /// Show what would change and write nothing.
    pub dry_run: bool,
    /// Where the download goes (default: `backups/` in the project).
    pub backup_dir: Option<PathBuf>,
    /// Where live changed what the source owns, keep the source as it is. The
    /// next push overwrites the live change.
    pub source_wins: bool,
    /// The live config may come from this Loxone Config release, which the
    /// lockfile does not expect.
    pub accept_version: Option<String>,
}

/// A rule declaration [`merge`] rewrote from the live rule.
#[derive(Debug, Serialize)]
pub(crate) struct RuleUpdate {
    pub rule: String,
    /// What changed, as source lines (`- …`, `+ …`) or `name "a" → "b"`
    pub changes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct MergeReport {
    /// `in-sync` (nothing to take over), `merged`, or `planned` (dry run)
    pub outcome: &'static str,
    /// The live config, as downloaded
    pub live: PathBuf,
    pub rules_updated: Vec<RuleUpdate>,
    /// Declarations of rules deleted in the app, removed from source
    pub rules_removed: Vec<String>,
    /// Live rules that no declaration owns, by name; a push keeps them
    pub rules_unmanaged: Vec<String>,
    /// Other live changes since the base that the source doesn't own (a
    /// plugin added in Loxone Config, say): taken over as they are
    pub live_kept: Vec<String>,
    /// Module files rewritten
    pub files: Vec<PathBuf>,
    /// The download became the project's base
    pub rebased: bool,
    /// The source has changes of its own the Miniserver does not run yet;
    /// the next push uploads them
    pub source_ahead: bool,
    /// The rules' change time recorded for the next push (unix seconds)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded: Option<i64>,
}

/// Take over what changed on the Miniserver since the base, so that the next
/// push loses nothing: rules edited in the app become source, the download
/// becomes the base, and the rules' change time is recorded.
///
/// - Refuses while `/sys/custom` holds changes no download carries (other than
///   the app-owned ones a push keeps anyway).
/// - Refuses when base and live differ in more than rules, users and access.
/// - Writes only once the module compiles to the live config byte for byte.
pub(crate) fn merge(ms: &dyn Miniserver, opts: &MergeOptions, quiet: bool) -> Result<MergeReport> {
    let say = |msg: &str| {
        if !quiet {
            eprintln!("{msg}");
        }
    };
    let project_file = Project::find(&opts.project).ok_or_else(|| {
        anyhow!(
            "No lox.toml in {}. `loxli config merge` updates a Lox Logic project: see `loxli logic help`.",
            opts.project.display()
        )
    })?;
    let project = Project::load(&project_file)?;
    check_target(ms, &project, &project_file)?;
    let backups = opts
        .backup_dir
        .clone()
        .unwrap_or_else(|| project.root.join("backups"));
    prepare_backup_dir(&backups)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();

    // Read the change time before the download: a later edit moves it past
    // the recorded one, and the next push sees that.
    let changed = match ms.rules_changed() {
        Ok(c) => c,
        Err(e) => {
            say(&format!(
                "Warning: cannot read when the rules last changed ({e:#}); nothing recorded."
            ));
            None
        }
    };

    say("Downloading the live config...");
    let (name, live_zip) = ms.download_newest()?;
    let live_xml = archive::extract_and_decompress(&live_zip)
        .with_context(|| format!("Cannot extract the live config {name}"))?;
    let live_path = backups.join(format!("{stamp}-merge.Loxone"));
    fs::write(backups.join(format!("{stamp}-merge.zip")), &live_zip)?;
    fs::write(&live_path, &live_xml)?;
    let live_doc = parse(&live_xml)?;

    // Custom changes are in no download: they cannot be taken over from one.
    let files = ms.custom_changes().with_context(|| {
        format!(
            "Cannot check {} for custom changes, which no download carries",
            ftp::CUSTOM_CHANGES_DIR
        )
    })?;
    let mut pending = custom_changes::describe(&files, Some(&live_xml));
    if !pending.is_empty() {
        let mut scratch = live_doc.clone();
        let app_owned = custom_changes::fold_app_owned(&mut scratch, &files);
        pending.retain(|c| !app_owned.iter().any(|u| u.eq_ignore_ascii_case(&c.uuid)));
    }
    if !pending.is_empty() {
        let list: String = pending
            .iter()
            .map(|c| format!("\n  {}", c.label()))
            .collect();
        bail!(
            "The Miniserver holds {} custom change(s) that no download carries:{list}\n\
             Load the project from the Miniserver in Loxone Config and save it, then run \
             `loxli config merge` again.",
            pending.len()
        );
    }

    let base_xml = fs::read(&project.base)
        .with_context(|| format!("Cannot read the base {}", project.base.display()))?;
    let sources =
        loxone_config::cli::module_sources(&project.module).map_err(|e| anyhow!("{e}"))?;
    let plan = plan_merge(
        &project,
        &sources,
        &parse(&base_xml)?,
        &live_doc,
        opts.source_wins,
        opts.accept_version.clone(),
    )
    .with_context(|| format!("Cannot merge {}", live_path.display()))?;

    let rebased = live_xml != base_xml;
    let lock_changes = plan.lock.to_json() != fs::read_to_string(&project.lock).unwrap_or_default();
    let mut report = MergeReport {
        outcome: "in-sync",
        live: live_path.clone(),
        rules_updated: plan
            .updated
            .iter()
            .map(|(rule, changes)| RuleUpdate {
                rule: rule.clone(),
                changes: changes.clone(),
            })
            .collect(),
        rules_removed: plan.removed.clone(),
        rules_unmanaged: plan.unmanaged.clone(),
        live_kept: plan.kept.clone(),
        files: plan.files.iter().map(|(p, _)| p.clone()).collect(),
        rebased,
        source_ahead: plan.source_ahead,
        recorded: None,
    };
    for u in &report.rules_updated {
        say(&format!("rule {}:", u.rule));
        for line in &u.changes {
            say(&format!("  {line}"));
        }
    }
    for slug in &report.rules_removed {
        say(&format!(
            "rule {slug}: deleted in the app, removed from source"
        ));
    }
    if !report.rules_unmanaged.is_empty() {
        say(&format!(
            "Not in source (a push keeps them as live; `loxli logic adopt` takes one over): {}",
            report
                .rules_unmanaged
                .iter()
                .map(|t| format!("{t:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !report.live_kept.is_empty() {
        say(&format!(
            "Kept as live (the source doesn't own them): {}",
            report.live_kept.join("; ")
        ));
    }
    let changes = !plan.is_empty() || rebased || lock_changes;
    if opts.dry_run {
        report.outcome = if changes { "planned" } else { "in-sync" };
        say("Dry run: nothing written.");
        return Ok(report);
    }
    if changes {
        for (path, text) in &plan.files {
            fs::write(path, text).with_context(|| format!("Cannot write {}", path.display()))?;
        }
        plan.lock.save(&project.lock)?;
        fs::write(&project.out, &plan.out)?;
        if rebased {
            let src = fs::read_to_string(&project_file)?;
            fs::write(
                &project_file,
                set_base(&src, &project_path(&live_path, &project.root))?,
            )?;
        }
        report.outcome = "merged";
    }
    if let Some(t) = changed {
        let path = project.root.join(APP_CHANGES_FILE);
        fs::write(&path, format!("{t}\n"))
            .with_context(|| format!("Cannot write {}", path.display()))?;
        report.recorded = Some(t);
    }
    let what = match (report.outcome, rebased) {
        ("in-sync", _) => "Nothing to take over.".to_string(),
        (_, true) => format!(
            "Merged. {} now points at {}.",
            project_file.display(),
            live_path.display()
        ),
        _ => "Merged.".to_string(),
    };
    say(&format!(
        "{what} Recorded the rules' change time; commit the module, the lock, lox.toml and \
         {APP_CHANGES_FILE}."
    ));
    if report.source_ahead {
        say(
            "The source has changes the Miniserver does not run yet; `loxli config push` uploads them.",
        );
    }
    Ok(report)
}

/// What [`merge`] would write for these module files.
pub(crate) fn plan_merge(
    project: &Project,
    sources: &[(PathBuf, String)],
    base: &LoxoneDoc,
    live: &LoxoneDoc,
    source_wins: bool,
    accept_version: Option<String>,
) -> Result<loxone_config::logic::RuleMerge> {
    use loxone_config::logic::{merge_rules, merge_rules_keeping_source};
    let lock = load_lock(project)?;
    let opts = compile_options(project, &lock, false, accept_version)?;
    let merge = if source_wins {
        merge_rules_keeping_source
    } else {
        merge_rules
    };
    merge(sources, base, live, &lock, &opts).map_err(|e| anyhow!("{e}"))
}

pub(crate) fn load_lock(project: &Project) -> Result<Lockfile> {
    Ok(if project.lock.exists() {
        Lockfile::load(&project.lock)?
    } else {
        Lockfile::new()
    })
}

/// One check of [`sync`].
#[derive(Debug, Serialize)]
pub(crate) struct SyncCheck {
    /// `live`, `source`, `lock`, `drift` or `app-changes`
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct SyncReport {
    pub in_sync: bool,
    pub base: PathBuf,
    /// The live config's file on the Miniserver
    pub live: String,
    /// Where the live download was saved, when it is not the base
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<PathBuf>,
    pub checks: Vec<SyncCheck>,
}

/// Check, read-only, that the project and the Miniserver agree, as right after
/// a verified push:
///
/// - `live`: the live config is the base (no semantic difference);
/// - `source`: compiling the module into the base gives the base;
/// - `lock`: that compile leaves the lockfile as it is;
/// - `drift`: the live config is what the lockfile recorded at the last compile;
/// - `app-changes`: the rules' change time is the recorded one.
///
/// A live config that differs from the base is saved under `backups/` to
/// review. Nothing else is written.
pub(crate) fn sync(ms: &dyn Miniserver, project_dir: &Path) -> Result<SyncReport> {
    let project_file = Project::find(project_dir).ok_or_else(|| {
        anyhow!(
            "No lox.toml in {}. `loxli config sync` checks a Lox Logic project: see `loxli logic help`.",
            project_dir.display()
        )
    })?;
    let project = Project::load(&project_file)?;
    check_target(ms, &project, &project_file)?;
    let base_xml = fs::read(&project.base)
        .with_context(|| format!("Cannot read the base {}", project.base.display()))?;
    let base_doc = parse(&base_xml)?;
    let (name, live_zip) = ms.download_newest()?;
    let live_xml = archive::extract_and_decompress(&live_zip)
        .with_context(|| format!("Cannot extract the live config {name}"))?;
    let live_doc = parse(&live_xml)?;
    let mut checks = Vec::new();
    let mut check = |name, ok, detail: String| checks.push(SyncCheck { name, ok, detail });

    let mut saved = None;
    let live_diff = loxone_config::diff::diff(&base_doc, &live_doc);
    if live_xml == base_xml {
        check("live", true, format!("{name} is the base"));
    } else if live_diff.is_empty() {
        check("live", true, format!("{name} matches the base"));
    } else {
        let backups = project.root.join("backups");
        prepare_backup_dir(&backups)?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = backups.join(format!("{stamp}-sync.Loxone"));
        fs::write(&path, &live_xml)?;
        check(
            "live",
            false,
            format!(
                "{name} differs from the base: {}. Review it with `loxli logic diff {} {}`.",
                summary(&live_diff),
                project.base.display(),
                path.display()
            ),
        );
        saved = Some(path);
    }

    let lock = if project.lock.exists() {
        Lockfile::load(&project.lock)?
    } else {
        Lockfile::new()
    };
    let lock_json = fs::read_to_string(&project.lock).unwrap_or_default();
    let mut scratch = lock.clone();
    let opts = PushOptions {
        project: project.root.clone(),
        force: false,
        reboot: false,
        patched_from: None,
        allow_removals: false,
        accept_version: None,
        backup_dir: None,
        discard_custom_changes: false,
        allow_app_changes: false,
    };
    match compile_project(&project, &base_xml, &mut scratch, &opts) {
        Ok(compiled) => {
            let d = loxone_config::diff::diff(&base_doc, &compiled);
            if d.is_empty() {
                check("source", true, "the module compiles to the base".into());
            } else {
                check(
                    "source",
                    false,
                    format!(
                        "the module changes the base: {}. Push it, or run `loxli logic diff`.",
                        summary(&d)
                    ),
                );
            }
            if scratch.to_json() == lock_json {
                check(
                    "lock",
                    true,
                    "the compile leaves the lockfile as it is".into(),
                );
            } else {
                check(
                    "lock",
                    false,
                    format!(
                        "compiling changes {}. Run `loxli logic compile` and commit the lockfile.",
                        project.lock.display()
                    ),
                );
            }
        }
        Err(e) => check("source", false, format!("{e:#}")),
    }

    match &lock.target.semantic_fingerprint {
        Some(recorded) if *recorded == loxone_config::diff::semantic_fingerprint(&live_doc) => {
            check(
                "drift",
                true,
                "the live config is the last compile's".into(),
            )
        }
        Some(_) => check(
            "drift",
            false,
            "the live config changed since the last compile. Run `loxli logic drift` on a download."
                .into(),
        ),
        None => check(
            "drift",
            false,
            format!(
                "{} has no record of the last compile. Compile once.",
                project.lock.display()
            ),
        ),
    }

    match ms.rules_changed() {
        Ok(None) => {}
        Ok(Some(changed)) => match recorded_app_changes(&project.root)? {
            Some(rec) if rec == changed => check(
                "app-changes",
                true,
                format!("rules unchanged since {}", local_time(changed)),
            ),
            Some(rec) => check(
                "app-changes",
                false,
                format!(
                    "the rules changed at {}, after the last verified push ({}). Take the \
                     change over with `loxli config merge` (see `loxli autopilot changed --explain \
                     --since {}`).",
                    local_time(changed),
                    local_time(rec),
                    project.base.display()
                ),
            ),
            None => check(
                "app-changes",
                false,
                format!("no change time recorded ({APP_CHANGES_FILE}); a verified push records it"),
            ),
        },
        Err(e) => check(
            "app-changes",
            false,
            format!("cannot read when the rules last changed: {e:#}"),
        ),
    }

    Ok(SyncReport {
        in_sync: checks.iter().all(|c| c.ok),
        base: project.base.clone(),
        live: name,
        saved,
        checks,
    })
}

impl SyncReport {
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for c in &self.checks {
            let mark = if c.ok { "✓" } else { "✗" };
            out.push_str(&format!("{mark}  {:<12} {}\n", c.name, c.detail));
        }
        let failed = self.checks.iter().filter(|c| !c.ok).count();
        if failed == 0 {
            out.push_str("\nIn sync.\n");
        } else {
            out.push_str(&format!(
                "\nNot in sync: {failed} of {} checks failed.\n",
                self.checks.len()
            ));
        }
        out
    }
}

/// The project must target the Miniserver of the connection settings.
fn check_target(ms: &dyn Miniserver, project: &Project, project_file: &Path) -> Result<()> {
    if let (Some(live), Some(want)) = (ms.serial(), &project.serial)
        && !live.eq_ignore_ascii_case(want)
    {
        bail!(
            "The project targets Miniserver {want}, but the connection settings point at {live}. \
             Pick the right one with `--ctx` / `loxli ctx use`, or fix `serial` in {}.",
            project_file.display()
        );
    }
    Ok(())
}

/// The rules' change time recorded after the last verified push.
fn recorded_app_changes(root: &Path) -> Result<Option<i64>> {
    let path = root.join(APP_CHANGES_FILE);
    match fs::read_to_string(&path) {
        Ok(s) => Ok(Some(s.trim().parse().with_context(|| {
            format!("{} does not hold a time in unix seconds", path.display())
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

/// Unix seconds as local time.
fn local_time(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| secs.to_string())
}

/// The app-changes guard. Rules edited in the app live in no download, so the
/// drift check cannot see them, and an upload deletes them. Their change time
/// tells: it must still be the one recorded after the last verified push.
///
/// - With `--force`, a moved time or a failed read stops the push unless
///   `--allow-app-changes`; a staging run only warns.
/// - A time that only a restart moved stops nothing.
/// - No recorded time (before the first verified push) stops nothing.
fn check_app_changes(
    ms: &dyn Miniserver,
    opts: &PushOptions,
    project: &Project,
    live_xml: &[u8],
    say: &dyn Fn(&str),
) -> Result<Option<AppChanges>> {
    let guard = opts.force && !opts.allow_app_changes;
    let changed = match ms.rules_changed() {
        Ok(Some(changed)) => changed,
        Ok(None) => return Ok(None),
        Err(e) if guard => bail!(
            "Cannot read when the Automatic Designer's rules last changed: {e:#}. \
             Push with --allow-app-changes to go ahead without this check."
        ),
        Err(e) => {
            say(&format!(
                "Warning: cannot read when the Automatic Designer's rules last changed: {e:#}"
            ));
            return Ok(None);
        }
    };
    let recorded = recorded_app_changes(&project.root)?;
    let moved = rules_moved(ms, project, live_xml, changed)?;
    match recorded {
        Some(rec) if moved => {
            let msg = format!(
                "The Automatic Designer's rules changed on the Miniserver at {}, after the last \
                 verified push ({}), and an upload deletes rule changes made in the app. Take them \
                 over with `loxli config merge` (see what changed with `loxli autopilot changed \
                 --explain --since {}`), or push with --allow-app-changes to discard them.",
                local_time(changed),
                local_time(rec),
                project.base.display()
            );
            if guard {
                bail!(msg);
            }
            if !opts.allow_app_changes {
                say(&format!("Warning: {msg}"));
            }
        }
        Some(_) => {}
        None => say(&format!(
            "No rule change time recorded yet ({APP_CHANGES_FILE}); a verified push records it."
        )),
    }
    Ok(Some(AppChanges {
        changed,
        recorded,
        moved,
    }))
}

/// Record the rules' change time after a verified push, for the next push's
/// guard. Read after the upload is loaded, since loading moves it too.
///
/// Right after a restart the Miniserver may not send states yet, so it is
/// asked again: without the new time the next push refuses.
fn record_app_changes(ms: &dyn Miniserver, root: &Path, say: &dyn Fn(&str)) -> Result<()> {
    let mut tries = 6;
    let changed = loop {
        match ms.rules_changed() {
            Err(_) if tries > 1 => tries -= 1,
            answer => break answer,
        }
        if !cfg!(test) {
            std::thread::sleep(Duration::from_secs(3));
        }
    };
    match changed {
        Ok(Some(changed)) => {
            let path = root.join(APP_CHANGES_FILE);
            fs::write(&path, format!("{changed}\n"))
                .with_context(|| format!("Cannot write {}", path.display()))?;
        }
        Ok(None) => {}
        Err(e) => say(&format!(
            "Warning: cannot record when the rules last changed ({e:#}). The next push refuses \
             until it runs with --allow-app-changes."
        )),
    }
    Ok(())
}

/// Right before the upload: the app may have changed something since the
/// custom changes were `seen`.
fn check_still(ms: &dyn Miniserver, mut seen: CustomFiles) -> Result<()> {
    let mut now = ms.custom_changes().with_context(|| {
        format!(
            "Cannot check {} once more before the upload",
            ftp::CUSTOM_CHANGES_DIR
        )
    })?;
    now.sort();
    seen.sort();
    if now != seen {
        bail!("Somebody changed something in the app during the push. Nothing was uploaded.");
    }
    Ok(())
}

/// Check the custom changes an upload would delete. Returns the pending ones,
/// the app-owned ones carried into `compiled` (phone push settings), and the
/// files it saw.
///
/// - With `--force`, pending changes stop the push unless `--discard-custom-changes`;
///   a staging run only warns. A failed check counts as changes present.
/// - A change to an object the upload deletes goes with it and stops nothing.
fn check_custom_changes(
    ms: &dyn Miniserver,
    opts: &PushOptions,
    live_xml: &[u8],
    compiled: &mut Vec<u8>,
    say: &dyn Fn(&str),
) -> Result<(Vec<CustomChange>, Vec<CustomChange>, CustomFiles)> {
    let refuse = opts.force && !opts.discard_custom_changes;
    let files = match ms.custom_changes() {
        Ok(files) => files,
        Err(e) if refuse => {
            return Err(e.context(format!(
                "Cannot check {} for custom changes, which loading the upload would delete. \
                 --discard-custom-changes pushes without the check.",
                ftp::CUSTOM_CHANGES_DIR
            )));
        }
        Err(e) => {
            say(&format!(
                "Warning: cannot check {} for custom changes: {e:#}",
                ftp::CUSTOM_CHANGES_DIR
            ));
            return Ok((Vec::new(), Vec::new(), Vec::new()));
        }
    };
    let mut pending = custom_changes::describe(&files, Some(live_xml));
    if pending.is_empty() {
        return Ok((pending, Vec::new(), files));
    }
    let mut kept_custom = Vec::new();
    if !opts.discard_custom_changes {
        let mut doc = parse(compiled)?;
        let folded = custom_changes::fold_app_owned(&mut doc, &files);
        if !folded.is_empty() {
            *compiled = doc.to_bytes();
            let (k, rest): (Vec<_>, Vec<_>) = pending
                .into_iter()
                .partition(|c| folded.iter().any(|u| u.eq_ignore_ascii_case(&c.uuid)));
            kept_custom = k;
            pending = rest;
            let list: String = kept_custom
                .iter()
                .map(|c| format!("\n  {}", c.label()))
                .collect();
            say(&format!(
                "Kept: custom changes that belong to the app (push settings of registered \
                 phones, users), carried into the upload:{list}"
            ));
        }
    }
    if pending.is_empty() {
        return Ok((pending, kept_custom, files));
    }
    let kept: std::collections::HashSet<String> = parse(compiled)?
        .objects()
        .into_iter()
        .map(|o| o.uuid.to_ascii_lowercase())
        .collect();
    for c in &mut pending {
        c.removed = !c.new && !kept.contains(&c.uuid.to_ascii_lowercase());
    }
    let (gone, pending): (Vec<_>, Vec<_>) = pending.into_iter().partition(|c| c.removed);
    if !gone.is_empty() {
        let list: String = gone.iter().map(|c| format!("\n  {}", c.label())).collect();
        say(&format!(
            "The Miniserver holds custom changes to objects the upload deletes; they go \
             with them:{list}"
        ));
    }
    if pending.is_empty() {
        return Ok((gone, kept_custom, files));
    }
    let list: String = pending
        .iter()
        .map(|c| format!("\n  {}", c.label()))
        .collect();
    let head = format!(
        "The Miniserver holds {} custom change(s) that are not in the program file \
         (made in the app, the web UI or through the API):{list}\n\
         Loading the upload deletes them.",
        pending.len()
    );
    if refuse {
        bail!(
            "{head} To keep them, load the project from the Miniserver in Loxone Config and \
             save it, then bring the project up to date with that download. To delete them \
             on purpose, push with --discard-custom-changes."
        );
    }
    if opts.force {
        say(&format!("{head} Deleting them (--discard-custom-changes)."));
    } else {
        say(&format!(
            "{head} `--force` will refuse while they are there (or delete them with \
             --discard-custom-changes)."
        ));
    }
    Ok((
        gone.into_iter().chain(pending).collect(),
        kept_custom,
        files,
    ))
}

/// After a push that changed controls of the app: does the Miniserver serve
/// the uploaded catalogue (`Some(false)`) or another one (`Some(true)`)?
/// Compares `lastModified`: the served catalogue may be filtered for the
/// user, so the rest can differ anyway. `updated`: the push updated the
/// catalogue. Only says what it finds; `None` when it cannot tell.
fn check_served_catalogue(
    ms: &dyn Miniserver,
    uploaded: &serde_json::Value,
    updated: bool,
    say: &dyn Fn(&str),
) -> Option<bool> {
    let served = match ms.app_catalogue().and_then(|b| app_catalogue::parse(&b)) {
        Ok(served) => served,
        Err(e) => {
            say(&format!(
                "Warning: cannot read the app catalogue the Miniserver serves: {e:#}"
            ));
            return None;
        }
    };
    let (Some(was), Some(now)) = (
        app_catalogue::last_modified(uploaded),
        app_catalogue::last_modified(&served),
    ) else {
        say("Warning: an app catalogue without lastModified; cannot tell which one it serves.");
        return None;
    };
    if was != now {
        say(&format!(
            "Warning: the Miniserver serves another app catalogue than the uploaded one \
             (lastModified {now}, uploaded {was})."
        ));
        return Some(true);
    }
    say(&if updated {
        format!("The Miniserver serves the updated app catalogue (lastModified {was}).")
    } else {
        format!(
            "The Miniserver serves the uploaded app catalogue (lastModified {was}): the app \
             still shows the changes named above as before until Loxone Config saves the project."
        )
    });
    Some(false)
}

/// `loxli logic compile` for the project, against `base` instead of the project's
/// own base.
fn compile_project(
    project: &Project,
    base: &[u8],
    lock: &mut Lockfile,
    opts: &PushOptions,
) -> Result<LoxoneDoc> {
    let module = loxone_config::cli::read_module(&project.module.display().to_string())
        .map_err(|e| anyhow!("{e}"))?;
    compile_module(
        project,
        &module,
        &parse(base)?,
        lock,
        opts.allow_removals,
        opts.accept_version.clone(),
    )
}

/// A module of the project compiled the way a push does it.
pub(crate) fn compile_module(
    project: &Project,
    module: &loxone_config::logic::Module,
    base: &LoxoneDoc,
    lock: &mut Lockfile,
    allow_removals: bool,
    accept_version: Option<String>,
) -> Result<LoxoneDoc> {
    let options = compile_options(project, lock, allow_removals, accept_version)?;
    compile(base, module, lock, &options).context("Compiling the module failed")
}

fn compile_options(
    project: &Project,
    lock: &Lockfile,
    allow_removals: bool,
    accept_version: Option<String>,
) -> Result<CompileOptions> {
    let serial = project
        .serial
        .clone()
        .or_else(|| lock.target.miniserver_serial.clone())
        .context("No serial in lox.toml and none recorded in the lockfile")?;
    Ok(CompileOptions {
        machine: loxone_config::uuid::parse_serial(&serial)?,
        accept_version,
        mint_time_unix: chrono::Utc::now().timestamp(),
        page_title: project.page.clone(),
        allow_removals,
        // Re-laying out a page is a deliberate `loxli logic compile --relayout`;
        // a push deploys the placement the project already has.
        relayout: Vec::new(),
    })
}

/// What the staged ZIP carries as `permissions.bin`.
struct Permissions {
    /// `unchanged`, `regenerated`, `kept` or `absent`
    status: &'static str,
    /// The regenerated file, when it differs from the live one.
    content: Option<Vec<u8>>,
    /// Why the live file stays as it is.
    kept_because: Option<String>,
    /// The kept file does not match the compiled assignments.
    stale: bool,
}

/// `permissions.bin` for the compiled config. Loxone Config writes it next to
/// the program, from the program and `LoxAPP3.json` (`loxone_config::permissions`).
/// Only when the generator reproduces the live file byte for byte does the
/// push trust it with the compiled config; otherwise the live file stays,
/// stale when the compiled config assigns users and groups differently.
/// `compiled_catalogue`: the catalogue staged with the compiled config, when
/// the push updates it.
fn permissions_for(
    live_zip: &[u8],
    live: &LoxoneDoc,
    compiled: &LoxoneDoc,
    compiled_catalogue: Option<&[u8]>,
) -> Result<Permissions> {
    use loxone_config::permissions::{assignments, encode, generate};
    let Some(bin) = archive::read_entry(live_zip, archive::PERMISSIONS_ENTRY)? else {
        return Ok(Permissions {
            status: "absent",
            content: None,
            kept_because: None,
            stale: false,
        });
    };
    let app = archive::read_entry(live_zip, app_catalogue::MEMBER)?
        .map(|a| String::from_utf8(a).map_err(|_| "LoxAPP3.json is not UTF-8".to_string()))
        .unwrap_or_else(|| Err("the download has no LoxAPP3.json".to_string()));
    let regenerated = app.and_then(|app| {
        let live_bin = generate(live, &app).map_err(|e| e.to_string())?;
        if encode(&live_bin) != bin {
            return Err("Lox Logic does not reproduce the live file".to_string());
        }
        let compiled_app = match compiled_catalogue {
            Some(c) => String::from_utf8(c.to_vec()).expect("Lox Logic writes UTF-8"),
            None => app,
        };
        Ok(encode(
            &generate(compiled, &compiled_app).map_err(|e| e.to_string())?,
        ))
    });
    Ok(match regenerated {
        Ok(new) if new == bin => Permissions {
            status: "unchanged",
            content: None,
            kept_because: None,
            stale: false,
        },
        Ok(new) => Permissions {
            status: "regenerated",
            content: Some(new),
            kept_because: None,
            stale: false,
        },
        Err(why) => Permissions {
            status: "kept",
            content: None,
            stale: assignments(live) != assignments(compiled),
            kept_because: Some(why),
        },
    })
}

fn parse(xml: &[u8]) -> Result<LoxoneDoc> {
    Ok(LoxoneDoc::parse(xml)?)
}

/// The user changes loading the upload of `compiled` would delete. With `--force` they stop the push unless
/// `--discard-custom-changes`; a staging run only reports them. Users that
/// cannot be read stop `--force` too.
fn user_changes(
    ms: &dyn Miniserver,
    compiled: &[u8],
    opts: &PushOptions,
    say: &dyn Fn(&str),
) -> Result<Vec<crate::push_users::PendingUserChange>> {
    use crate::push_users::{UNREADABLE, UserChangesPending, pending_in};
    let refuse = opts.force && !opts.discard_custom_changes;
    let pending = match ms.live_users() {
        Ok(users) => pending_in(compiled, &users)?,
        Err(e) if refuse => return Err(e.context(UNREADABLE)),
        Err(e) => {
            say(&format!(
                "Warning: cannot read the users to check for user changes: {e:#}"
            ));
            return Ok(Vec::new());
        }
    };
    if pending.is_empty() {
        return Ok(pending);
    }
    if refuse {
        return Err(UserChangesPending(pending).into());
    }
    say(if opts.force {
        "Deleting these user changes (--discard-custom-changes):"
    } else {
        "Loading the upload would delete these user changes made on the Miniserver. \
         --force refuses unless --discard-custom-changes:"
    });
    for p in &pending {
        say(&format!("  {}: {}", p.user, p.changes.join("; ")));
    }
    Ok(pending)
}

/// What the push changes, live → compiled. The logic view leaves out refs,
/// pages and the document; when only those differ (a title claim renaming
/// the refs that copy a title, say), the semantic diff's totals say so
/// instead of an empty list.
fn change_lines(live: &[u8], compiled: &[u8]) -> Result<Vec<String>> {
    let lines = logic::diff_lines(live, compiled)?;
    if !lines.is_empty() {
        return Ok(lines);
    }
    let d = loxone_config::diff::diff(&parse(live)?, &parse(compiled)?);
    Ok(vec![if d.is_empty() {
        "no semantic changes: only bytes outside the logic differ".to_string()
    } else {
        format!("refs, pages or document only: {}", summary(&d))
    }])
}

/// One-line totals of a semantic diff.
fn summary(d: &loxone_config::diff::DocDiff) -> String {
    let parts = [
        (d.added.len(), "added"),
        (d.removed.len(), "removed"),
        (d.renamed.len(), "renamed"),
        (d.param_changes.len(), "parameter changes"),
        (d.placements.len(), "room/category changes"),
        (d.wires_added.len(), "wires added"),
        (d.wires_removed.len(), "wires removed"),
        (d.access.len(), "user/access changes"),
    ];
    parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Create the backup directory; a new one gets a `.gitignore`, because real
/// configs carry personal data and the project is usually a git repo.
pub(crate) fn prepare_backup_dir(dir: &Path) -> Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir).with_context(|| format!("Cannot create {}", dir.display()))?;
        fs::write(
            dir.join(".gitignore"),
            "# Miniserver configs carry personal data — keep them out of git.\n*\n",
        )?;
    }
    Ok(())
}

/// `path` as lox.toml writes it: relative to the project when it is inside,
/// with forward slashes.
fn project_path(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

/// lox.toml with its `base = "…"` line pointing at `base`; every other line
/// (comments included) stays as it is.
fn set_base(src: &str, base: &str) -> Result<String> {
    if base.contains('"') {
        bail!("Cannot write {base:?} into lox.toml: paths with quotes are not supported");
    }
    let mut found = false;
    let lines: Vec<String> = src
        .lines()
        .map(|line| {
            let key = line.trim_start().split('=').next().unwrap_or("").trim();
            if !found && key == "base" && line.contains('=') {
                found = true;
                format!("base = \"{base}\"")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !found {
        bail!("lox.toml has no `base = \"…\"` line to update");
    }
    let mut out = lines.join("\n");
    if src.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push_users::{self, UserChangesPending};
    use std::cell::RefCell;

    /// A Miniserver in memory: serves its current config ZIP; an upload
    /// becomes the current config on a program restart or reboot, as
    /// `sps_new.zip` does.
    struct FakeMiniserver {
        serial: Option<String>,
        current: RefCell<Vec<u8>>,
        /// The user management; `None` refuses to show it.
        users: Option<Vec<crate::usermgmt::User>>,
        uploaded: RefCell<Option<Vec<u8>>>,
        reboots: RefCell<usize>,
        restarts: RefCell<usize>,
        /// The files of /sys/custom; `None`: listing it fails
        custom: Option<Vec<(String, Vec<u8>)>>,
        /// The rules' change time; `Err` when reading it fails
        rules_changed: RefCell<Result<Option<i64>, String>>,
        /// How many reads of it fail after loading an upload
        silent_after_load: std::cell::Cell<usize>,
        starts: Vec<i64>,
        /// What the app adds to `custom` once it was listed
        custom_later: Vec<(String, Vec<u8>)>,
        listed: std::cell::Cell<bool>,
    }

    impl FakeMiniserver {
        fn new(zip: Vec<u8>) -> Self {
            FakeMiniserver {
                serial: Some("504F94112233".into()),
                current: RefCell::new(zip),
                users: Some(Vec::new()),
                uploaded: RefCell::new(None),
                reboots: RefCell::new(0),
                restarts: RefCell::new(0),
                custom: Some(Vec::new()),
                rules_changed: RefCell::new(Ok(Some(1_000))),
                silent_after_load: Default::default(),
                starts: Vec::new(),
                custom_later: Vec::new(),
                listed: Default::default(),
            }
        }
    }

    impl FakeMiniserver {
        /// What loading `sps_new.zip` does: the upload becomes the program.
        /// Loading also moves the rules' change time, as a program write does.
        fn load(&self) {
            if let Some(zip) = self.uploaded.borrow_mut().take() {
                *self.current.borrow_mut() = zip;
                if let Ok(Some(t)) = &mut *self.rules_changed.borrow_mut() {
                    *t += 100;
                }
            }
        }
        /// How often the push applied an upload, either way.
        fn applies(&self) -> usize {
            *self.reboots.borrow() + *self.restarts.borrow()
        }
    }

    impl Miniserver for FakeMiniserver {
        fn serial(&self) -> Option<String> {
            self.serial.clone()
        }
        fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
            self.users.clone().ok_or_else(|| {
                anyhow!(
                    "the Miniserver refused to show its user management. Connect as a user \
                     with the right to manage users: `loxli setup set --user <admin>`"
                )
            })
        }
        fn download_newest(&self) -> Result<(String, Vec<u8>)> {
            Ok((
                "sps_100_20261029120000.zip".into(),
                self.current.borrow().clone(),
            ))
        }
        fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
            let mut files = self
                .custom
                .clone()
                .ok_or_else(|| anyhow!("550 Permission denied"))?;
            if self.listed.replace(true) {
                files.extend(self.custom_later.clone());
            }
            Ok(files)
        }
        fn upload(&self, zip: &[u8]) -> Result<()> {
            *self.uploaded.borrow_mut() = Some(zip.to_vec());
            Ok(())
        }
        fn restart_program(&self) -> Result<()> {
            *self.restarts.borrow_mut() += 1;
            self.load();
            Ok(())
        }
        fn wait_until_loaded(&self, _before: &str) -> Result<()> {
            Ok(())
        }
        fn reboot(&self) -> Result<()> {
            *self.reboots.borrow_mut() += 1;
            self.load();
            Ok(())
        }
        fn wait_until_up(&self) -> Result<()> {
            Ok(())
        }
        /// Serves the catalogue of the config it runs, as is.
        fn app_catalogue(&self) -> Result<Vec<u8>> {
            use std::io::Read;
            let zip = self.current.borrow().clone();
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip))?;
            let mut file = archive.by_name(app_catalogue::MEMBER)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        }
        fn rules_changed(&self) -> Result<Option<i64>> {
            let silent = self.silent_after_load.get();
            if self.applies() > 0 && silent > 0 {
                self.silent_after_load.set(silent - 1);
                bail!("Timeout waiting for state");
            }
            self.rules_changed.borrow().clone().map_err(|e| anyhow!(e))
        }
        fn program_starts(&self) -> Result<Vec<i64>> {
            Ok(self.starts.clone())
        }
    }

    /// A config ZIP as the Miniserver serves it: sps0.LoxCC plus a side file.
    fn config_zip(xml: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("sps0.LoxCC", opts).unwrap();
        w.write_all(&archive::compress_loxcc(xml).unwrap()).unwrap();
        w.start_file("sps0.LoxPLAN", opts).unwrap();
        w.write_all(b"plan").unwrap();
        w.finish().unwrap().into_inner()
    }

    const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/crates/loxone-config/examples");

    /// Lox Logic's example project in a temp dir, with the base next to it.
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let src = Path::new(EXAMPLES).join("project");
        fs::copy(
            src.join("pool.lock.json"),
            dir.path().join("pool.lock.json"),
        )
        .unwrap();
        fs::create_dir(dir.path().join("pages")).unwrap();
        for entry in fs::read_dir(src.join("pages")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(
                entry.path(),
                dir.path().join("pages").join(entry.file_name()),
            )
            .unwrap();
        }
        fs::copy(
            Path::new(EXAMPLES).join("configs/pool.Loxone"),
            dir.path().join("pool.Loxone"),
        )
        .unwrap();
        let toml = fs::read_to_string(src.join("lox.toml"))
            .unwrap()
            .replace("../configs/pool.Loxone", "pool.Loxone");
        fs::write(dir.path().join("lox.toml"), toml).unwrap();
        dir
    }

    fn options(dir: &Path, force: bool) -> PushOptions {
        PushOptions {
            project: dir.to_path_buf(),
            force,
            patched_from: None,
            allow_removals: false,
            accept_version: None,
            backup_dir: None,
            discard_custom_changes: false,
            reboot: false,
            allow_app_changes: false,
        }
    }

    fn base(dir: &Path) -> Vec<u8> {
        fs::read(dir.join("pool.Loxone")).unwrap()
    }

    #[test]
    fn push_uploads_restarts_verifies_and_moves_the_base() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));

        let report = push(&ms, &options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert!(!report.rebased);
        assert!(report.changes.iter().any(|l| l.starts_with('=')));
        // Loaded by a program restart, as Loxone Config's save does.
        assert_eq!(*ms.restarts.borrow(), 1);
        assert_eq!(*ms.reboots.borrow(), 0);
        // The Miniserver runs exactly the compiled file, side files untouched.
        let compiled = fs::read(report.compiled.unwrap()).unwrap();
        let live = ms.current.borrow().clone();
        assert_eq!(archive::extract_and_decompress(&live).unwrap(), compiled);
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(live)).unwrap();
        assert!(archive.by_name("sps0.LoxPLAN").is_ok());
        // The project moved forward: out, lock, base.
        assert_eq!(fs::read(dir.path().join("out.Loxone")).unwrap(), compiled);
        let verified = report.verified.unwrap();
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let rel = project_path(&verified, dir.path());
        assert!(toml.contains(&format!("base = \"{rel}\"")), "{toml}");
        assert!(rel.starts_with("backups/"));
        assert!(toml.starts_with('#'), "comments survive");
        // The lock of a compile into the new base: it reproduces it exactly.
        assert_eq!(report.fixpoint, Some(true));
        let lock = Lockfile::load(&dir.path().join("pool.lock.json")).unwrap();
        assert_eq!(
            lock.target.source_config_sha256,
            Some(loxone_config::lock::sha256_hex(
                &fs::read(&verified).unwrap()
            ))
        );
        // The backups dir keeps real configs out of git.
        assert!(dir.path().join("backups/.gitignore").exists());
        // Pushing again: nothing left to do.
        let again = push(&ms, &options(dir.path(), true), true).unwrap();
        assert_eq!(again.outcome, "nothing-to-push");
        assert_eq!(ms.applies(), 1);
    }

    fn recorded(dir: &Path) -> Option<String> {
        fs::read_to_string(dir.join(APP_CHANGES_FILE)).ok()
    }

    #[test]
    fn push_records_the_rule_change_time_after_loading() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let report = push(&ms, &options(dir.path(), true), true).unwrap();
        assert_eq!(report.outcome, "pushed");
        let app = report.app_changes.unwrap();
        assert_eq!((app.changed, app.recorded, app.moved), (1_000, None, false));
        // Recorded after the load, which moved the time.
        assert_eq!(recorded(dir.path()).as_deref(), Some("1100\n"));
    }

    #[test]
    fn push_refuses_when_the_rules_changed_since_the_last_push() {
        let dir = project();
        fs::write(dir.path().join(APP_CHANGES_FILE), "900\n").unwrap();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        assert!(err.to_string().contains("--allow-app-changes"), "{err}");
        assert!(err.to_string().contains("--explain --since"), "{err}");
        assert_eq!(ms.applies(), 0);
        assert!(ms.uploaded.borrow().is_none());

        // Staging only reports it.
        let staged = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(staged.outcome, "staged");
        assert!(staged.app_changes.unwrap().moved);

        // On purpose: push, and record the new time.
        let opts = PushOptions {
            allow_app_changes: true,
            ..options(dir.path(), true)
        };
        assert_eq!(push(&ms, &opts, true).unwrap().outcome, "pushed");
        assert_eq!(recorded(dir.path()).as_deref(), Some("1100\n"));
    }

    #[test]
    fn push_goes_ahead_when_the_miniserver_only_restarted() {
        let dir = project();
        fs::write(dir.path().join(APP_CHANGES_FILE), "900\n").unwrap();
        let mut ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        ms.starts = vec![500, 998];
        let opts = options(dir.path(), true);

        // the app left a change, or cannot be asked
        ms.custom = Some(vec![("x.LoxCC".into(), Vec::new())]);
        assert!(push(&ms, &opts, true).is_err());
        ms.custom = None;
        assert!(push(&ms, &opts, true).is_err());
        ms.custom = Some(Vec::new());

        // the time is not that of a start
        ms.starts = vec![500, 980, 1_001];
        assert!(push(&ms, &opts, true).is_err());
        assert_eq!(ms.applies(), 0);

        ms.starts = vec![500, 998];
        let report = push(&ms, &opts, true).unwrap();
        assert_eq!(report.outcome, "pushed");
        assert!(!report.app_changes.unwrap().moved);
        assert_eq!(recorded(dir.path()).as_deref(), Some("1100\n"));
    }

    #[test]
    fn a_restart_does_not_excuse_another_program() {
        let dir = project();
        let project = Project::load(&Project::find(dir.path()).unwrap()).unwrap();
        let mut ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        ms.starts = vec![998];
        assert!(only_restarted(&ms, &project, &base(dir.path()), 1_000));
        assert!(!only_restarted(&ms, &project, b"<other/>", 1_000));
    }

    #[test]
    fn program_starts_come_from_the_log() {
        let log = "\u{feff}2009-01-01 01:00:30.524;PRG Start 13.1\r\n\
                   2026-12-06 21:43:19.834;Program started: /lx/prog/a.LoxCC\r\nbroken\r\n";
        let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 6)
            .and_then(|d| d.and_hms_opt(21, 43, 19))
            .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
            .unwrap();
        assert_eq!(program_starts(log), [at.timestamp()]);
    }

    #[test]
    fn push_goes_ahead_when_the_rules_are_as_recorded() {
        let dir = project();
        fs::write(dir.path().join(APP_CHANGES_FILE), "1000\n").unwrap();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let report = push(&ms, &options(dir.path(), true), true).unwrap();
        assert_eq!(report.outcome, "pushed");
        assert!(!report.app_changes.unwrap().moved);
    }

    #[test]
    fn an_unreadable_rule_change_time_stops_force_only() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        *ms.rules_changed.borrow_mut() = Err("Timeout waiting for state".into());
        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        assert!(err.to_string().contains("--allow-app-changes"), "{err}");
        assert_eq!(ms.applies(), 0);
        let staged = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(staged.outcome, "staged");
        assert!(staged.app_changes.is_none());
    }

    #[test]
    fn a_push_records_the_change_time_once_the_miniserver_tells_it() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        ms.silent_after_load.set(3);
        push(&ms, &options(dir.path(), true), true).unwrap();
        assert_eq!(recorded(dir.path()).as_deref(), Some("1100\n"));
    }

    #[test]
    fn a_miniserver_without_automatic_designer_has_no_guard() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        *ms.rules_changed.borrow_mut() = Ok(None);
        let report = push(&ms, &options(dir.path(), true), true).unwrap();
        assert_eq!(report.outcome, "pushed");
        assert!(report.app_changes.is_none());
        assert!(recorded(dir.path()).is_none());
    }

    fn failed(report: &SyncReport) -> Vec<&'static str> {
        report
            .checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| c.name)
            .collect()
    }

    #[test]
    fn sync_passes_right_after_a_verified_push() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        // Before: the module changes the base, nothing is recorded.
        let before = sync(&ms, dir.path()).unwrap();
        assert!(!before.in_sync);
        assert_eq!(failed(&before), ["source", "drift", "app-changes"]);

        push(&ms, &options(dir.path(), true), true).unwrap();
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let after = sync(&ms, dir.path()).unwrap();
        assert!(after.in_sync, "{}", after.text());
        assert_eq!(after.checks.len(), 5);
        assert!(after.saved.is_none());
        assert!(after.text().ends_with("In sync.\n"));
        // Read-only: the project is as the push left it.
        assert_eq!(
            fs::read_to_string(dir.path().join("lox.toml")).unwrap(),
            toml
        );
    }

    #[test]
    fn sync_names_a_live_change_and_saves_the_download() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        push(&ms, &options(dir.path(), true), true).unwrap();
        // A rename in Loxone Config, and a rule edited in the app.
        let live = archive::extract_and_decompress(&ms.current.borrow()).unwrap();
        let live = String::from_utf8(live).unwrap();
        let title = live
            .split("Title=\"")
            .nth(3)
            .and_then(|s| s.split('"').next())
            .unwrap()
            .to_string();
        let live = live.replacen(&format!("Title=\"{title}\""), "Title=\"Renamed\"", 1);
        *ms.current.borrow_mut() = config_zip(live.as_bytes());
        *ms.rules_changed.borrow_mut() = Ok(Some(5_000));

        let report = sync(&ms, dir.path()).unwrap();
        assert!(!report.in_sync);
        assert_eq!(failed(&report), ["live", "drift", "app-changes"]);
        let saved = report.saved.unwrap();
        assert_eq!(fs::read_to_string(&saved).unwrap(), live);
        assert!(report.checks[0].detail.contains("loxli logic diff"));
    }

    #[test]
    fn push_with_reboot_reboots_instead() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let opts = PushOptions {
            reboot: true,
            ..options(dir.path(), true)
        };
        let report = push(&ms, &opts, true).unwrap();
        assert_eq!(report.outcome, "pushed");
        assert_eq!(*ms.reboots.borrow(), 1);
        assert_eq!(*ms.restarts.borrow(), 0);
        let compiled = fs::read(report.compiled.unwrap()).unwrap();
        let live = ms.current.borrow().clone();
        assert_eq!(archive::extract_and_decompress(&live).unwrap(), compiled);
    }

    #[test]
    fn push_without_force_stages_and_leaves_everything_alone() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let lock = fs::read(dir.path().join("pool.lock.json")).unwrap();

        let report = push(&ms, &options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "staged");
        assert!(ms.uploaded.borrow().is_none());
        assert_eq!(ms.applies(), 0);
        let staged = fs::read(report.staged.unwrap()).unwrap();
        let compiled = fs::read(report.compiled.unwrap()).unwrap();
        assert_eq!(archive::extract_and_decompress(&staged).unwrap(), compiled);
        assert_eq!(
            fs::read_to_string(dir.path().join("lox.toml")).unwrap(),
            toml
        );
        assert_eq!(fs::read(dir.path().join("pool.lock.json")).unwrap(), lock);
        assert!(!dir.path().join("out.Loxone").exists());
    }

    /// The project with users in its base, and a Miniserver that runs the
    /// base and whose user management matches it.
    fn project_with_users() -> (tempfile::TempDir, FakeMiniserver) {
        let dir = project();
        let xml = String::from_utf8(base(dir.path())).unwrap().replacen(
            "<C Type=\"PlaceCaption\"",
            &format!(
                "{}\n<C Type=\"PlaceCaption\"",
                push_users::tests::users_xml()
            ),
            1,
        );
        fs::write(dir.path().join("pool.Loxone"), &xml).unwrap();
        let mut ms = FakeMiniserver::new(config_zip(xml.as_bytes()));
        ms.users = Some(push_users::tests::live_users());
        (dir, ms)
    }

    /// alice learned a second tag in the app since the program was saved.
    fn learn_a_tag_live(ms: &mut FakeMiniserver) {
        let alice = &mut ms.users.as_mut().unwrap()[0];
        alice.last_edit = Some(562000500);
        alice.nfc_tags.push(crate::usermgmt::NfcTag {
            name: "alice card".into(),
            id: "04 D4 E5 F6".into(),
        });
    }

    #[test]
    fn push_goes_ahead_when_the_users_match_the_program_file() {
        let (dir, ms) = project_with_users();

        let report = push(&ms, &options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert!(report.user_changes_pending.is_empty());
    }

    #[test]
    fn push_refuses_to_discard_user_changes() {
        let (dir, mut ms) = project_with_users();
        learn_a_tag_live(&mut ms);

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();

        let pending = err.downcast_ref::<UserChangesPending>().expect("typed");
        assert_eq!(pending.0.len(), 1);
        assert_eq!(crate::categorize_error(&err), "user_changes_pending");
        let msg = err.to_string();
        assert!(msg.contains("alice (last edit: "), "{msg}");
        assert!(
            msg.contains("NFC tags: 2 (alice phone, alice card) live"),
            "{msg}"
        );
        assert!(ms.uploaded.borrow().is_none());
        assert_eq!(ms.applies(), 0);
    }

    #[test]
    fn staging_reports_the_user_changes_an_upload_would_discard() {
        let (dir, mut ms) = project_with_users();
        learn_a_tag_live(&mut ms);

        let report = push(&ms, &options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "staged");
        let pending = &report.user_changes_pending;
        assert_eq!(pending[0].user, "alice");
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["user_changes_pending"][0]["user"], "alice");
        assert_eq!(
            json["user_changes_pending"][0]["changes"][1],
            pending[0].changes[1]
        );
    }

    #[test]
    fn discard_custom_changes_deletes_user_changes_too() {
        let (dir, mut ms) = project_with_users();
        learn_a_tag_live(&mut ms);
        let mut opts = options(dir.path(), true);
        opts.discard_custom_changes = true;

        let report = push(&ms, &opts, true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert_eq!(report.user_changes_pending[0].user, "alice");
    }

    #[test]
    fn users_that_cannot_be_read_stop_force_only() {
        let (dir, mut ms) = project_with_users();
        ms.users = None;

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("Cannot read the Miniserver's users"), "{msg}");
        assert!(msg.contains("loxli setup set --user"), "{msg}");
        assert!(msg.contains("--discard-custom-changes"), "{msg}");
        assert!(ms.uploaded.borrow().is_none());

        let staged = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(staged.outcome, "staged");
        assert!(staged.user_changes_pending.is_empty());

        let mut opts = options(dir.path(), true);
        opts.discard_custom_changes = true;
        let report = push(&ms, &opts, true).unwrap();
        assert_eq!(report.outcome, "pushed");
    }

    #[test]
    fn changes_name_ref_renames_the_logic_view_leaves_out() {
        let dir = project();
        let live = base(dir.path());
        let renamed = String::from_utf8(live.clone())
            .unwrap()
            .replacen(
                r#"Title="Netzbezug" Nio="4""#,
                r#"Title="Netzbezug neu" Nio="4""#,
                1,
            )
            .into_bytes();
        assert_ne!(renamed, live);
        assert!(logic::diff_lines(&live, &renamed).unwrap().is_empty());

        let lines = change_lines(&live, &renamed).unwrap();

        assert_eq!(lines, ["refs, pages or document only: 1 renamed"]);
    }

    #[test]
    fn push_refuses_when_the_logic_changed_live() {
        let dir = project();
        let base_xml = String::from_utf8(base(dir.path())).unwrap();
        // Someone renamed a block in Loxone Config since the base.
        let title = base_xml
            .split("Title=\"")
            .nth(3)
            .and_then(|s| s.split('"').next())
            .unwrap()
            .to_string();
        let live = base_xml.replacen(
            &format!("Title=\"{title}\""),
            "Title=\"Renamed in Config\"",
            1,
        );
        assert_ne!(live, base_xml);
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();

        assert!(err.to_string().contains("changed since the base"), "{err}");
        assert!(ms.uploaded.borrow().is_none());
    }

    #[test]
    fn push_compiles_against_live_when_only_non_logic_bytes_differ() {
        let dir = project();
        // A change outside the logic: the sensor was taken out of the
        // visualization in the app.
        let base_xml = String::from_utf8(base(dir.path())).unwrap();
        let live = base_xml.replacen("<IoData Visu=\"true\" ", "<IoData ", 1);
        assert_ne!(live, base_xml);
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));

        let report = push(&ms, &options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert!(report.rebased);
        let compiled = String::from_utf8(fs::read(report.compiled.unwrap()).unwrap()).unwrap();
        assert_eq!(
            compiled.matches("Visu=\"true\"").count(),
            live.matches("Visu=\"true\"").count(),
            "the live visualization setting is kept"
        );
    }

    fn merge_options(dir: &Path, dry_run: bool) -> MergeOptions {
        MergeOptions {
            project: dir.to_path_buf(),
            dry_run,
            backup_dir: None,
            source_wins: false,
            accept_version: None,
        }
    }

    /// The module files of the example project with their text.
    fn module_text(dir: &Path) -> Vec<(PathBuf, String)> {
        loxone_config::cli::module_sources(&dir.join("pages")).unwrap()
    }

    #[test]
    fn merge_with_nothing_to_take_over_records_the_change_time() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        *ms.rules_changed.borrow_mut() = Ok(Some(2_000));
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let sources = module_text(dir.path());

        let report = merge(&ms, &merge_options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "in-sync");
        assert!(!report.rebased && report.files.is_empty());
        assert_eq!(report.recorded, Some(2_000));
        assert_eq!(recorded(dir.path()).as_deref(), Some("2000\n"));
        assert_eq!(
            fs::read_to_string(dir.path().join("lox.toml")).unwrap(),
            toml
        );
        assert_eq!(module_text(dir.path()), sources);
        // The app-changes guard lets the next push through; the example's
        // source is still ahead of the live config, which only a push resolves.
        let sync = sync(&ms, dir.path()).unwrap();
        assert_eq!(failed(&sync), ["source", "drift"], "{}", sync.text());
    }

    #[test]
    fn merge_moves_the_base_to_the_live_config() {
        let dir = project();
        let live = String::from_utf8(base(dir.path()))
            .unwrap()
            .replace("NextNote=\"1\"", "NextNote=\"2\"");
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));

        let report = merge(&ms, &merge_options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "merged");
        assert!(report.rebased && report.source_ahead);
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let rel = project_path(&report.live, dir.path());
        assert!(toml.contains(&format!("base = \"{rel}\"")), "{toml}");
        assert_eq!(fs::read(&report.live).unwrap(), live.as_bytes());
        // The source is ahead of the base, so the output carries the live
        // config plus the source's own changes, ready for the next push.
        let out = fs::read_to_string(dir.path().join("out.Loxone")).unwrap();
        assert!(out.contains("NextNote=\"2\""), "the live change is kept");
        let sync = sync(&ms, dir.path()).unwrap();
        assert_eq!(failed(&sync), ["source", "drift"], "{}", sync.text());
    }

    #[test]
    fn merge_dry_run_writes_nothing() {
        let dir = project();
        let live = String::from_utf8(base(dir.path()))
            .unwrap()
            .replace("NextNote=\"1\"", "NextNote=\"2\"");
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();

        let report = merge(&ms, &merge_options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "planned");
        assert_eq!(report.recorded, None);
        assert_eq!(recorded(dir.path()), None);
        assert_eq!(
            fs::read_to_string(dir.path().join("lox.toml")).unwrap(),
            toml
        );
        assert!(!dir.path().join("out.Loxone").exists());
    }

    #[test]
    fn merge_refuses_while_custom_changes_are_pending() {
        let dir = project();
        let (ms, title) = with_custom_change(dir.path());
        let e = merge(&ms, &merge_options(dir.path(), false), true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("custom change") && e.contains(&title), "{e}");
        assert!(e.contains("Loxone Config"), "{e}");
        assert_eq!(recorded(dir.path()), None);
    }

    #[test]
    fn merge_refuses_a_live_change_to_what_the_source_owns() {
        let dir = project();
        let xml = String::from_utf8(base(dir.path())).unwrap();
        // The source claims the title of the extern `lampe`.
        let lock_path = dir.path().join("pool.lock.json");
        let mut lock = Lockfile::load(&lock_path).unwrap();
        let uuid = lock.externals["lampe"].uuid.clone();
        lock.attr_claims.insert(uuid.clone(), Default::default());
        lock.save(&lock_path).unwrap();
        let doc = LoxoneDoc::parse(xml.as_bytes()).unwrap();
        let title = doc
            .objects()
            .into_iter()
            .find(|o| o.uuid == uuid)
            .and_then(|o| o.title)
            .unwrap();
        let live = xml.replacen(
            &format!("U=\"{uuid}\" Title=\"{title}\""),
            &format!("U=\"{uuid}\" Title=\"{title} neu\""),
            1,
        );
        assert_ne!(live, xml);
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));
        let e = format!(
            "{:#}",
            merge(&ms, &merge_options(dir.path(), false), true).unwrap_err()
        );
        assert!(e.contains("changed what the source owns"), "{e}");
        assert!(recorded(dir.path()).is_none(), "nothing written");

        // unless the source is to win
        let opts = MergeOptions {
            source_wins: true,
            ..merge_options(dir.path(), false)
        };
        let report = merge(&ms, &opts, true).unwrap();
        assert_eq!(report.outcome, "merged");
        assert_eq!(fs::read(&report.live).unwrap(), live.as_bytes());
    }

    #[test]
    fn merge_keeps_a_live_change_the_source_does_not_own() {
        let dir = project();
        let xml = String::from_utf8(base(dir.path())).unwrap();
        let lock = Lockfile::load(&dir.path().join("pool.lock.json")).unwrap();
        let doc = LoxoneDoc::parse(xml.as_bytes()).unwrap();
        let known = |u: &str| {
            lock.objects.values().any(|l| l.uuid == u)
                || lock.externals.values().any(|e| e.uuid == u)
        };
        let obj = doc
            .objects()
            .into_iter()
            .find(|o| {
                !known(&o.uuid)
                    && !matches!(o.block_type.as_str(), "Page" | "Place" | "Category")
                    && o.title.as_deref().is_some_and(|t| t.len() > 2)
            })
            .expect("a titled object the source doesn't know");
        let title = obj.title.unwrap();
        let live = xml.replacen(
            &format!("Title=\"{title}\""),
            &format!("Title=\"{title} neu\""),
            1,
        );
        assert_ne!(live, xml);
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));

        let report = merge(&ms, &merge_options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "merged");
        assert!(report.rebased);
        assert_eq!(report.live_kept.len(), 1, "{:?}", report.live_kept);
        assert!(report.live_kept[0].contains(&format!("{title} neu")));
        let out = fs::read_to_string(dir.path().join("out.Loxone")).unwrap();
        assert!(
            out.contains(&format!("Title=\"{title} neu\"")),
            "the rename is kept"
        );
    }

    fn with_custom_change(dir: &Path) -> (FakeMiniserver, String) {
        let xml = base(dir);
        let doc = LoxoneDoc::parse(&xml).unwrap();
        let obj = doc
            .objects()
            .into_iter()
            .find(|o| o.title.is_some() && o.block_type != "Page")
            .unwrap();
        let fragment = format!(r#"<C Type="{}" U="{}"/>"#, obj.block_type, obj.uuid);
        let mut ms = FakeMiniserver::new(config_zip(&xml));
        ms.custom = Some(vec![(
            format!("{}.LoxCC", obj.uuid),
            archive::compress_loxcc(fragment.as_bytes()).unwrap(),
        )]);
        (ms, obj.title.unwrap())
    }

    #[test]
    fn push_refuses_while_custom_changes_are_pending() {
        let dir = project();
        let (ms, title) = with_custom_change(dir.path());

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("1 custom change(s)"), "{msg}");
        assert!(msg.contains(&format!("\"{title}\"")), "{msg}");
        assert!(msg.contains("--discard-custom-changes"), "{msg}");
        assert!(ms.uploaded.borrow().is_none());
        assert_eq!(ms.applies(), 0);
    }

    #[test]
    fn push_keeps_the_push_settings_of_registered_phones() {
        // Base and live hold a registered phone; the app changed its push
        // settings (one /sys/custom file for the phone, one for its caption),
        // and another block's change is pending too.
        let dir = project();
        let phones = concat!(
            r#"<C Type="LoxCaption" V="178" U="0f000000-0000-0010-ffff000000000000" Title="Registrierte Geräte" Cl="0,0,0" WF="16384" CaptionType="28" SubType="28">"#,
            r#"<C Type="PuDe" V="178" U="0f000000-0000-0011-ffff000000000000" Title="Registriertes Gerät" Cl="0,0,0" WF="4210688" pTkn="t1" PCfg="-388" Usr="0f000000-0000-0020-ffff000000000000" DevT="Phone" DevOs="android"/>"#,
            "</C>"
        );
        let base_xml = String::from_utf8(base(dir.path())).unwrap();
        let at = base_xml.rfind("</C>").unwrap();
        let with_phone = format!("{}{phones}{}", &base_xml[..at], &base_xml[at..]);
        fs::write(dir.path().join("pool.Loxone"), &with_phone).unwrap();
        let phone = r#"<C Type="PuDe" V="178" U="0f000000-0000-0011-ffff000000000000" Title="Registriertes Gerät" Cl="0,0,0" WF="20987904" pTkn="t1" PCfg="-385" Usr="0f000000-0000-0020-ffff000000000000" DevT="Phone" DevOs="android"/>"#;
        let caption = format!(
            r#"<C Type="LoxCaption" V="178" U="0f000000-0000-0010-ffff000000000000" Title="Registrierte Geräte" Cl="0,0,0" WF="16793600" CaptionType="28" SubType="28">{phone}</C>"#
        );
        let lcc = |uuid: &str, xml: &str| {
            (
                format!("{uuid}.LoxCC"),
                archive::compress_loxcc(xml.as_bytes()).unwrap(),
            )
        };
        let mut ms = FakeMiniserver::new(config_zip(with_phone.as_bytes()));
        ms.custom = Some(vec![
            lcc("0f000000-0000-0011-ffff000000000000", phone),
            lcc("0f000000-0000-0010-ffff000000000000", &caption),
        ]);

        let report = push(&ms, &options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert!(report.custom_changes_pending.is_empty());
        assert_eq!(report.custom_changes_kept.len(), 2);
        let compiled = String::from_utf8(fs::read(report.compiled.unwrap()).unwrap()).unwrap();
        assert!(
            compiled.contains(r#"WF="4210688" pTkn="t1" PCfg="-385""#),
            "{compiled}"
        );
        assert!(compiled.contains(r#"WF="16384" CaptionType="28""#));

        // Next to a change the program owns, the push still refuses, naming
        // only that one.
        let dir = project();
        fs::write(dir.path().join("pool.Loxone"), &with_phone).unwrap();
        let (other, title) = with_custom_change(dir.path());
        let mut files = other.custom.clone().unwrap();
        files.extend(ms.custom.clone().unwrap());
        let mut ms = FakeMiniserver::new(config_zip(with_phone.as_bytes()));
        ms.custom = Some(files);
        let err = push(&ms, &options(dir.path(), true), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("1 custom change(s)"), "{err}");
        assert!(err.contains(&format!("\"{title}\"")), "{err}");
        assert!(ms.uploaded.borrow().is_none());
    }

    #[test]
    fn push_refuses_a_custom_change_made_meanwhile() {
        let dir = project();
        let (mut ms, _) = with_custom_change(dir.path());
        ms.custom_later = ms.custom.replace(Vec::new()).unwrap();
        let toml = fs::read_to_string(dir.path().join("lox.toml")).unwrap();
        let e = push(&ms, &options(dir.path(), true), true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("Nothing was uploaded"), "{e}");
        assert!(ms.uploaded.borrow().is_none());
        assert_eq!(ms.applies(), 0);
        assert_eq!(
            fs::read_to_string(dir.path().join("lox.toml")).unwrap(),
            toml
        );
    }

    #[test]
    fn push_discards_custom_changes_on_purpose() {
        let dir = project();
        let (ms, title) = with_custom_change(dir.path());
        let mut opts = options(dir.path(), true);
        opts.discard_custom_changes = true;

        let report = push(&ms, &opts, true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert_eq!(report.custom_changes_pending.len(), 1);
        assert_eq!(
            report.custom_changes_pending[0].title.as_deref(),
            Some(title.as_str())
        );
        assert!(!report.custom_changes_pending[0].new);
    }

    #[test]
    fn a_custom_change_to_a_removed_block_goes_with_it() {
        // The Miniserver runs the example's compiled module; its app
        // changed the block the source now removes.
        let dir = project();
        let deployed = fs::read(Path::new(EXAMPLES).join("project/out.Loxone")).unwrap();
        fs::write(dir.path().join("pool.Loxone"), &deployed).unwrap();
        let netz_warnung = "1ff9b180-0000-0007-ffff504f94112233";
        let fragment = format!(r#"<C Type="GreaterEqual" U="{netz_warnung}"/>"#);
        let mut ms = FakeMiniserver::new(config_zip(&deployed));
        ms.custom = Some(vec![(
            format!("{netz_warnung}.LoxCC"),
            archive::compress_loxcc(fragment.as_bytes()).unwrap(),
        )]);
        fs::write(
            dir.path().join("pages/technik.loxl"),
            "page \"Technik\"\n\nremoved netz_warnung\n",
        )
        .unwrap();
        let mut opts = options(dir.path(), true);
        opts.allow_removals = true;

        let report = push(&ms, &opts, true).unwrap();

        assert_eq!(report.outcome, "pushed");
        assert_eq!(report.custom_changes_pending.len(), 1);
        assert!(report.custom_changes_pending[0].removed);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["custom_changes_pending"][0]["removed"], true);
        assert!(
            report.custom_changes_pending[0]
                .label()
                .contains("the upload deletes it too")
        );
    }

    #[test]
    fn staging_reports_custom_changes_without_refusing() {
        let dir = project();
        let (ms, _) = with_custom_change(dir.path());

        let report = push(&ms, &options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "staged");
        assert_eq!(report.custom_changes_pending.len(), 1);
        let json = serde_json::to_value(&report).unwrap();
        assert!(json["custom_changes_pending"][0]["type"].is_string());
    }

    #[test]
    fn a_failed_custom_changes_check_stops_force_but_not_staging() {
        let dir = project();
        let mut ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        ms.custom = None;

        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        assert!(format!("{err:#}").contains("550"), "{err:#}");
        assert!(ms.uploaded.borrow().is_none());

        let staged = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(staged.outcome, "staged");

        let mut opts = options(dir.path(), true);
        opts.discard_custom_changes = true;
        assert_eq!(push(&ms, &opts, true).unwrap().outcome, "pushed");
    }

    #[test]
    fn the_served_catalogue_tells_whether_it_is_the_uploaded_one() {
        use std::io::Write;
        let uploaded = r#"{"lastModified":"2026-10-29 17:15:28","controls":{}}"#;
        let zip_with = |catalogue: &str| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file(app_catalogue::MEMBER, opts).unwrap();
            w.write_all(catalogue.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let uploaded_json = app_catalogue::parse(uploaded.as_bytes()).unwrap();
        let said = RefCell::new(Vec::<String>::new());
        let say = |m: &str| said.borrow_mut().push(m.to_string());

        let same = FakeMiniserver::new(zip_with(uploaded));
        assert_eq!(
            check_served_catalogue(&same, &uploaded_json, false, &say),
            Some(false)
        );
        assert!(said.borrow()[0].contains("2026-10-29 17:15:28"));

        let rebuilt = FakeMiniserver::new(zip_with(
            r#"{"lastModified":"2026-10-29 18:02:11","controls":{}}"#,
        ));
        assert_eq!(
            check_served_catalogue(&rebuilt, &uploaded_json, true, &say),
            Some(true)
        );

        let none = FakeMiniserver::new(config_zip(b"<x/>"));
        assert_eq!(
            check_served_catalogue(&none, &uploaded_json, false, &say),
            None
        );
    }

    #[test]
    fn push_carries_a_rename_into_the_app_catalogue() {
        use std::io::Write;
        let dir = project();
        fs::write(
            dir.path().join("pages/zz_name.loxl"),
            "extern technik = Switch(uuid: \"30000006-0000-0060-ffff504f94112233\")\n\
             technik.title = \"Poolpumpe\"\n",
        )
        .unwrap();
        let pumpe = "30000006-0000-0060-ffff504f94112233";
        let catalogue = format!(
            "\u{feff}{{\"lastModified\":\"2026-10-29 17:15:28\",\"controls\":{{\"U:{pumpe}\":\
             {{\"name\":\"Freigabe\",\"type\":\"Switch\",\"uuidAction\":\"{pumpe}\"}}}}}}"
        );
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("sps0.LoxCC", opts).unwrap();
        w.write_all(&archive::compress_loxcc(&base(dir.path())).unwrap())
            .unwrap();
        w.start_file(app_catalogue::MEMBER, opts).unwrap();
        w.write_all(catalogue.as_bytes()).unwrap();
        let ms = FakeMiniserver::new(w.finish().unwrap().into_inner());

        let report = push(&ms, &options(dir.path(), true), true).unwrap();

        assert_eq!(report.outcome, "pushed");
        let changes: Vec<&str> = report
            .app_catalogue_updated
            .iter()
            .map(|e| e.change.as_str())
            .collect();
        assert_eq!(changes, ["renamed \"Freigabe\" → \"Poolpumpe\""]);
        assert!(report.app_catalogue_stale.is_empty());
        let staged = fs::read(report.staged.as_ref().unwrap()).unwrap();
        let uploaded = app_catalogue::parse(
            &archive::read_entry(&staged, app_catalogue::MEMBER)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            uploaded["controls"][format!("U:{pumpe}")]["name"],
            "Poolpumpe"
        );
        assert_ne!(
            app_catalogue::last_modified(&uploaded),
            Some("2026-10-29 17:15:28")
        );
        // The fake serves what it was given: the updated catalogue.
        assert_eq!(report.app_catalogue_rebuilt, Some(false));
    }

    #[test]
    fn push_keeps_users_and_access_as_live() {
        let dir = project();
        // Base and live both have a user; since the base, the app gave her
        // a second tag and access to a Code Touch (synthetic values).
        let user = "\t\t<C Type=\"LoxCaption\" V=\"175\" U=\"50000000-0000-0001-ffff504f94112233\" \
                    Title=\"Users and Permissions\" CaptionType=\"20\" SubType=\"20\">\r\n\
                    \t\t\t<C Type=\"User\" V=\"175\" U=\"50000001-0000-0010-ffff504f94112233\" \
                    Title=\"alice\" LastEdit=\"562500000\" NFCArr=\"0A1B\" NFCNArr=\"Key fob\"/>\r\n\
                    \t\t</C>\r\n";
        let anchor = "\t\t<C Type=\"VirtualInCaption\"";
        let base_xml = String::from_utf8(base(dir.path())).unwrap().replacen(
            anchor,
            &format!("{user}{anchor}"),
            1,
        );
        fs::write(dir.path().join("pool.Loxone"), &base_xml).unwrap();
        let live = base_xml.replacen(
            r#"LastEdit="562500000" NFCArr="0A1B" NFCNArr="Key fob"/>"#,
            r#"LastEdit="562522922" NFCArr="0A1B;2C3D" NFCNArr="Key fob;Phone"/>"#,
            1,
        );
        assert_ne!(live, base_xml);
        let ms = FakeMiniserver::new(config_zip(live.as_bytes()));

        let report = push(&ms, &options(dir.path(), false), true).unwrap();

        assert_eq!(report.outcome, "staged");
        assert!(report.rebased);
        assert_eq!(report.kept_as_live.len(), 2, "{:?}", report.kept_as_live);
        assert!(report.kept_as_live[0].starts_with(r#"user "alice": NFC tag "Phone" added"#));
        assert!(report.kept_as_live[1].starts_with(r#"user "alice": last edit"#));
        let compiled = fs::read(report.compiled.as_ref().unwrap()).unwrap();
        let compiled = String::from_utf8(compiled).unwrap();
        assert!(
            compiled.contains(r#"NFCNArr="Key fob;Phone""#),
            "live users stay"
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["kept_as_live"].as_array().unwrap().len(), 2);
    }

    // ── permissions.bin ─────────────────────────────────────────────────

    const DOOR: &str = "50000009-0000-0090-ffff504f94112233";

    /// The example base with users, an access schedule, a task list and an
    /// NFC Code Touch that alice may open (all synthetic).
    fn base_with_users(dir: &Path) -> String {
        let tree = format!(
            "\t\t<C Type=\"LoxCaption\" V=\"175\" U=\"50000000-0000-0001-ffff504f94112233\" \
             Title=\"Users and Permissions\" CaptionType=\"20\" SubType=\"20\">\r\n\
             \t\t\t<C Type=\"User\" V=\"175\" U=\"50000001-0000-0010-ffff504f94112233\" \
             Title=\"alice\" UsR=\"-1\" NFCArr=\"0A1B\" NFCNArr=\"Key fob\">\r\n\
             \t\t\t\t<PH NUM=\"1\">\r\n\
             \t\t\t\t\t<PRM REF=\"{DOOR}\" TIM=\"50000006-0000-0060-ffff504f94112233\"/>\r\n\
             \t\t\t\t</PH>\r\n\
             \t\t\t</C>\r\n\
             \t\t\t<C Type=\"User\" V=\"175\" U=\"50000002-0000-0020-ffff504f94112233\" \
             Title=\"bob\" UsR=\"129\"/>\r\n\
             \t\t\t<C Type=\"SwitchingTimer\" V=\"175\" U=\"50000006-0000-0060-ffff504f94112233\" \
             Title=\"Always\"/>\r\n\
             \t\t</C>\r\n\
             \t\t<C Type=\"TaskCaption\" V=\"175\" U=\"50000011-0000-0110-ffff504f94112233\" \
             Title=\"Tasks\"/>\r\n\
             \t\t<C Type=\"Page\" V=\"175\" U=\"50000008-0000-0080-ffff504f94112233\" \
             Title=\"Eingang\">\r\n\
             \t\t\t<C Type=\"NfcCodeTouch\" V=\"175\" U=\"{DOOR}\" Title=\"Front door\">\r\n\
             \t\t\t\t<Co K=\"Q1\" U=\"50000009-0000-0091-00ffaaaaaaaa5009\"/>\r\n\
             \t\t\t</C>\r\n\
             \t\t</C>\r\n"
        );
        let anchor = "\t\t<C Type=\"VirtualInCaption\"";
        let xml =
            String::from_utf8(base(dir))
                .unwrap()
                .replacen(anchor, &format!("{tree}{anchor}"), 1);
        fs::write(dir.join("pool.Loxone"), &xml).unwrap();
        xml
    }

    /// A LoxAPP3.json listing the Code Touch, BOM in front as Loxone writes it.
    fn loxapp3() -> String {
        let keys = [
            "operatingMode",
            "sunrise",
            "sunset",
            "pastTasks",
            "plannedTasks",
            "notifications",
            "modifications",
            "favColorSequences",
            "favColors",
            "miniserverTime",
            "liveSearch",
            "userSettings",
            "userSettingsTs",
            "cloudservice",
            "trustVersion",
            "propsVersion",
            "hasInternet",
        ];
        let globals: Vec<String> = keys
            .iter()
            .zip(1..)
            .map(|(k, n): (&&str, u32)| {
                format!(r#""{k}": "60000000-0000-{n:04x}-ffff504f94112233""#)
            })
            .collect();
        format!(
            "\u{feff}{{\"globalStates\": {{{}}}, \"controls\": {{\"{DOOR}\": {{\"type\": \
             \"NfcCodeTouch\", \"room\": \"x\", \"states\": {{\"history\": \
             \"60000000-0000-0101-ffff504f94112233\"}}}}}}}}",
            globals.join(", ")
        )
    }

    /// A download with LoxAPP3.json and the given permissions.bin.
    fn zip_with_permissions(xml: &[u8], permissions: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("sps0.LoxCC", opts).unwrap();
        w.write_all(&archive::compress_loxcc(xml).unwrap()).unwrap();
        w.start_file("LoxAPP3.json", opts).unwrap();
        w.write_all(loxapp3().as_bytes()).unwrap();
        w.start_file("permissions.bin", opts).unwrap();
        w.write_all(permissions).unwrap();
        w.finish().unwrap().into_inner()
    }

    fn generated(xml: &[u8]) -> Vec<u8> {
        let doc = LoxoneDoc::parse(xml).unwrap();
        loxone_config::permissions::encode(
            &loxone_config::permissions::generate(&doc, &loxapp3()).unwrap(),
        )
    }

    /// The project module also gives bob access to the Code Touch.
    fn grant_bob(dir: &Path) {
        fs::write(
            dir.join("pages/zz_access.loxl"),
            format!(
                "extern front_door = NfcCodeTouch(uuid: \"{DOOR}\")\n\n\
                 access residents\n\tuser \"alice\": \"Always\"\n\tuser \"bob\": \"Always\"\nend\n\n\
                 front_door.access = residents\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn push_regenerates_permissions_for_the_compiled_access() {
        let dir = project();
        let live = base_with_users(dir.path());
        grant_bob(dir.path());
        let live_bin = generated(live.as_bytes());
        let ms = FakeMiniserver::new(zip_with_permissions(live.as_bytes(), &live_bin));

        let report = push(&ms, &options(dir.path(), false), true).unwrap();

        assert_eq!(report.permissions, Some("regenerated"));
        assert!(!report.permissions_stale);
        let compiled = fs::read(report.compiled.as_ref().unwrap()).unwrap();
        let staged = fs::read(report.staged.as_ref().unwrap()).unwrap();
        let staged_bin = archive::read_entry(&staged, archive::PERMISSIONS_ENTRY)
            .unwrap()
            .unwrap();
        assert_eq!(staged_bin, generated(&compiled));
        assert_ne!(staged_bin, live_bin, "bob now opens the door");
        assert_eq!(
            archive::read_entry(&staged, app_catalogue::MEMBER).unwrap(),
            Some(loxapp3().into_bytes()),
            "LoxAPP3.json stays as downloaded"
        );
    }

    #[test]
    fn push_keeps_a_permissions_bin_it_cannot_reproduce_and_says_it_is_stale() {
        let dir = project();
        let live = base_with_users(dir.path());
        let foreign = vec![0x42; 32];
        let ms = FakeMiniserver::new(zip_with_permissions(live.as_bytes(), &foreign));

        // No access change: the kept file is still right.
        let report = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(report.permissions, Some("kept"));
        assert!(!report.permissions_stale);

        // bob gains access, but the file cannot follow.
        grant_bob(dir.path());
        let report = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(report.permissions, Some("kept"));
        assert!(report.permissions_stale);
        let staged = fs::read(report.staged.as_ref().unwrap()).unwrap();
        assert_eq!(
            archive::read_entry(&staged, archive::PERMISSIONS_ENTRY).unwrap(),
            Some(foreign)
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["permissions"], "kept");
        assert_eq!(json["permissions_stale"], true);
    }

    #[test]
    fn push_without_permissions_bin_says_absent() {
        let dir = project();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let report = push(&ms, &options(dir.path(), false), true).unwrap();
        assert_eq!(report.permissions, Some("absent"));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["permissions_stale"], false);
    }

    #[test]
    fn push_refuses_another_miniserver() {
        let dir = project();
        let mut ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        ms.serial = Some("504F94AABBCC".into());
        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        assert!(err.to_string().contains("504F94AABBCC"), "{err}");
    }

    #[test]
    fn push_with_patched_from_needs_the_exact_download() {
        let dir = project();
        let source = dir.path().join("download.Loxone");
        fs::write(&source, b"<C Type=\"Document\"/>").unwrap();
        let ms = FakeMiniserver::new(config_zip(&base(dir.path())));
        let mut opts = options(dir.path(), true);
        opts.patched_from = Some(source);
        let err = push(&ms, &opts, true).unwrap_err();
        assert!(err.to_string().contains("patched base"), "{err}");
    }

    #[test]
    fn push_without_a_project_explains_what_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        let ms = FakeMiniserver::new(Vec::new());
        let err = push(&ms, &options(dir.path(), true), true).unwrap_err();
        assert!(err.to_string().contains("No lox.toml"), "{err}");
    }

    /// A real project against a real download, Miniserver faked:
    /// `LOX_PUSH_PROJECT=<copy of a project> LOX_PUSH_LIVE=<download.zip>
    /// cargo test real_project -- --nocapture`. It pushes with --force, so
    /// the project directory changes — point it at a copy.
    #[test]
    fn push_real_project() {
        let (Some(project), Some(live)) = (
            std::env::var_os("LOX_PUSH_PROJECT"),
            std::env::var_os("LOX_PUSH_LIVE"),
        ) else {
            return;
        };
        let mut ms = FakeMiniserver::new(fs::read(live).unwrap());
        ms.serial = None;
        let report = push(&ms, &options(Path::new(&project), true), false).unwrap();
        eprintln!("{}", serde_json::to_string_pretty(&report).unwrap());
    }

    #[test]
    fn set_base_rewrites_only_the_base_line() {
        let src = "# comment with base = \"x\"\nbase = \"old.Loxone\"\nmodule = \"pages\"\n";
        assert_eq!(
            set_base(src, "backups/new.Loxone").unwrap(),
            "# comment with base = \"x\"\nbase = \"backups/new.Loxone\"\nmodule = \"pages\"\n"
        );
        assert!(set_base("module = \"pages\"\n", "x").is_err());
        assert!(set_base("base = \"a\"\n", "we\"ird").is_err());
    }

    #[test]
    fn project_path_is_relative_inside_the_project() {
        let root = Path::new("/p");
        assert_eq!(
            project_path(Path::new("/p/backups/a.Loxone"), root),
            "backups/a.Loxone"
        );
        assert_eq!(
            project_path(Path::new("/elsewhere/a.Loxone"), root),
            "/elsewhere/a.Loxone"
        );
    }
}
