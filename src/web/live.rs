//! The Miniserver as a save sees it, through the hub's connection: another
//! login is slow on a Miniserver with many tokens, and may even restart it.

use super::hub::{Hub, Pause};
use crate::config_push::{LiveMiniserver, Miniserver};
use anyhow::Result;
use std::cell::RefCell;
use std::sync::Arc;

pub struct Live {
    hub: Arc<Hub>,
    ms: LiveMiniserver,
    /// From a restart until the hub is needed again
    pause: RefCell<Option<Pause>>,
}

impl Live {
    pub fn new(hub: Arc<Hub>) -> Live {
        Live {
            ms: LiveMiniserver::new(hub.cfg.clone()),
            hub,
            pause: RefCell::default(),
        }
    }
}

impl Miniserver for Live {
    fn serial(&self) -> Option<String> {
        self.ms.serial()
    }
    fn live_users(&self) -> Result<Vec<crate::usermgmt::User>> {
        self.ms.live_users()
    }
    fn download_newest(&self) -> Result<(String, Vec<u8>)> {
        self.ms.download_newest()
    }
    fn custom_changes(&self) -> Result<Vec<(String, Vec<u8>)>> {
        self.ms.custom_changes()
    }
    fn upload(&self, zip: &[u8]) -> Result<()> {
        self.ms.upload(zip)
    }
    fn restart_program(&self) -> Result<()> {
        self.pause.replace(Some(self.hub.pause()));
        self.ms.restart_program()
    }
    fn wait_until_loaded(&self, before: &str) -> Result<()> {
        self.ms.wait_until_loaded(before)
    }
    fn reboot(&self) -> Result<()> {
        self.pause.replace(Some(self.hub.pause()));
        self.ms.reboot()
    }
    fn wait_until_up(&self) -> Result<()> {
        self.ms.wait_until_up()
    }
    fn app_catalogue(&self) -> Result<Vec<u8>> {
        self.ms.app_catalogue()
    }
    fn rules_changed(&self) -> Result<Option<i64>> {
        self.pause.replace(None);
        self.hub.rules_changed()
    }
    fn program_starts(&self) -> Result<Vec<i64>> {
        self.ms.program_starts()
    }
}
