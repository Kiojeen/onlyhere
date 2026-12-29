//! How far the search is, and a way to stop it.
use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    process::Child,
    sync::{Mutex, atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed}},
};

#[derive(Default)]
pub struct Watch {
    /// Files met so far.
    pub files: AtomicU64,
    pub repos: AtomicUsize,
    pub repos_done: AtomicUsize,
    stop: AtomicBool,
    next: AtomicU32,
    running: Mutex<HashMap<u32, Child>>,
}
impl Watch {
    /// Ends the search soon. Git commands that are still busy are ended too.
    pub fn stop(&self) {
        let mut running = self.running.lock().unwrap();
        self.stop.store(true, Relaxed);
        running.values_mut().for_each(|c| { let _ = c.kill(); });
    }
    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
    pub(crate) fn running(&self, mut child: Child) -> u32 {
        let id = self.next.fetch_add(1, Relaxed);
        let mut running = self.running.lock().unwrap();
        if self.stopped() {
            let _ = child.kill();
        }
        running.insert(id, child);
        id
    }
    /// Call when the command has closed its output. Tells whether it went well.
    pub(crate) fn ended(&self, id: u32) -> Result<bool> {
        let child = self.running.lock().unwrap().remove(&id);
        Ok(child.context("git was lost")?.wait()?.success())
    }
}
