use super::*;
use fastvibe_core::repository::Snapshot;

/// The picked rows are independent of the session open in the workspace.
#[derive(Default)]
pub(in crate::ui) struct Selection {
    pub(super) ids: Vec<Uuid>,
    anchor: Option<Uuid>,
    last_front: Option<Uuid>,
    pub(super) order: Vec<Uuid>,
}

impl Selection {
    pub(super) fn clear(&mut self) -> bool {
        let had_selection = !self.ids.is_empty() || self.anchor.is_some();
        self.ids.clear();
        self.anchor = None;
        had_selection
    }

    pub(super) fn pick(&mut self, id: Uuid, front: Option<Uuid>, modifiers: Modifiers) -> bool {
        if platform_modifier(modifiers) && !modifiers.shift && !modifiers.alt {
            if let Some(index) = self.ids.iter().position(|picked| *picked == id) {
                self.ids.remove(index);
            } else {
                self.ids.push(id);
            }
            self.anchor = Some(id);
        } else if modifiers.shift && !modifiers.platform && !modifiers.control && !modifiers.alt {
            let anchor = self.anchor.or(front);
            let from = self.order.iter().position(|row| Some(*row) == anchor);
            let to = self.order.iter().position(|row| *row == id);
            if let (Some(a), Some(b)) = (from, to) {
                self.ids = self.order[a.min(b)..=a.max(b)].to_vec();
                self.anchor = anchor;
            } else {
                self.ids = vec![id];
                self.anchor = Some(id);
            }
        } else {
            self.clear();
            return false;
        }
        true
    }

    pub(super) fn group(&self, row: Uuid) -> Option<&[Uuid]> {
        (self.ids.len() > 1 && self.ids.contains(&row)).then_some(&self.ids)
    }

    pub(in crate::ui) fn sync(&mut self, front: Option<Uuid>, snapshot: &Snapshot) {
        if let Some(front) = front
            && self
                .last_front
                .replace(front)
                .is_some_and(|last| last != front)
        {
            self.clear();
        }
        if self.ids.is_empty() && self.anchor.is_none() {
            return;
        }
        let projects: HashSet<_> = snapshot
            .projects
            .iter()
            .filter(|p| !p.archived)
            .map(|p| p.id)
            .collect();
        let listed: HashSet<_> = snapshot
            .sessions
            .iter()
            .filter(|s| !s.archived && projects.contains(&s.project_id))
            .map(|s| s.id)
            .collect();
        self.ids.retain(|id| listed.contains(id));
        self.anchor = self.anchor.filter(|id| listed.contains(id));
    }
}

pub(super) fn platform_modifier(m: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    }
}

#[cfg(test)]
mod tests {
    use super::{Modifiers, Selection, Uuid};
    use fastvibe_core::repository::Repository;

    fn toggle() -> Modifiers {
        Modifiers {
            platform: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            ..Default::default()
        }
    }
    fn range() -> Modifiers {
        Modifiers {
            shift: true,
            ..Default::default()
        }
    }

    #[test]
    fn ranges_follow_visible_order_and_keep_the_last_toggle_as_anchor() {
        let [a, b, c, d, hidden] = std::array::from_fn(|_| Uuid::new_v4());
        let mut picked = Selection {
            order: vec![a, b, c, d],
            ..Default::default()
        };
        assert!(picked.pick(a, Some(c), range()));
        assert_eq!(picked.ids, [a, b, c]);
        picked.pick(d, Some(c), range());
        assert_eq!(picked.ids, [c, d]);
        picked.pick(d, Some(c), toggle());
        assert_eq!(picked.ids, [c]);
        assert!(picked.group(c).is_none());
        picked.pick(b, Some(a), range());
        assert_eq!(picked.group(b).unwrap(), [b, c, d]);
        assert!(picked.group(a).is_none());
        picked.clear();
        picked.pick(b, Some(hidden), range());
        assert_eq!(picked.ids, [b]);
        assert!(!picked.pick(d, Some(b), Modifiers::default()));
        assert!(picked.ids.is_empty() && picked.anchor.is_none());
    }

    #[test]
    fn navigation_and_archiving_prune_picks_without_losing_them_on_a_page() -> anyhow::Result<()> {
        let db = Repository::memory()?;
        let p = db.add_project(std::env::current_dir()?)?;
        let a = db.create_session(p)?;
        let b = db.create_session(p)?;
        let mut picked = Selection::default();
        let snapshot = db.snapshot()?;
        picked.sync(Some(a), &snapshot);
        picked.pick(a, Some(a), toggle());
        picked.pick(b, Some(a), toggle());
        picked.sync(None, &snapshot);
        picked.sync(Some(a), &snapshot);
        assert_eq!(picked.group(a).unwrap(), [a, b]);
        db.archive(b, false, true)?;
        picked.sync(Some(a), &db.snapshot()?);
        assert_eq!(picked.ids, [a]);
        assert_eq!(picked.anchor, None);
        picked.sync(Some(b), &snapshot);
        assert!(picked.ids.is_empty());
        Ok(())
    }
}
