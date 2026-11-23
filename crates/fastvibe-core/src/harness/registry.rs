//! Open identifiers and registration: adding a harness requires no UI switch.
use super::{AgentRequest, AgentRun, Harness, HarnessId, git_activity};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, sync::Arc};
#[derive(Default)]
pub struct HarnessRegistry {
    entries: BTreeMap<HarnessId, Arc<dyn Harness>>,
    git_runs: git_activity::Worktrees,
}
impl HarnessRegistry {
    pub fn register(&mut self, harness: Arc<dyn Harness>) -> Result<()> {
        let id = harness.id();
        ensure!(
            !self.entries.contains_key(&id),
            "Harness {} is already registered",
            id.key()
        );
        self.entries.insert(id, harness);
        Ok(())
    }
    pub fn get(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        self.entries.get(&id).cloned()
    }
    pub fn list(&self) -> Vec<Arc<dyn Harness>> {
        self.entries.values().cloned().collect()
    }

    pub fn run(&self, harness: Arc<dyn Harness>, request: AgentRequest) -> AgentRun {
        git_activity::run(harness, request, self.git_runs.clone(), "gh".into())
    }
}
