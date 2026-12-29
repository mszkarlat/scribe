// The project box's list (`p`): the git projects under the config's `project-roots`, kept for the
// session. Each time the box opens they are walked again in the background, the list held shown
// meanwhile, so a project cloned since turns up without a restart. Closing the box does not stop
// a walk: on a home folder it can take seconds, and reopening would start it over. The walk itself is
// `files::walk_repos`, run by the run loop; this holds only which walk is current and its result.
use super::finder::Listed;
use super::pane::{Ticket, is_current};

#[derive(Debug, Default)]
pub struct Projects {
    list: Option<Listed>,
    /// The walk running, if any.
    ticket: Option<Ticket>,
    /// The box opened since the last walk began: walk again.
    wanted: bool,
    next_ticket: u64,
}

impl Projects {
    /// The box opened: the projects are walked again unless a walk is running already.
    pub fn want(&mut self) {
        self.wanted = true;
    }

    /// A ticket for walking, when one is wanted and none runs.
    pub fn request(&mut self) -> Option<Ticket> {
        if !self.wanted || self.ticket.is_some() {
            return None;
        }
        self.wanted = false;
        self.next_ticket += 1;
        let ticket = Ticket::new(self.next_ticket);
        self.ticket = Some(ticket.clone());
        Some(ticket)
    }

    /// Whether `ticket` is the walk running: its progress is still wanted.
    pub fn is_listing(&self, ticket: &Ticket) -> bool {
        let mut held = self.ticket.clone();
        is_current(&mut held, ticket)
    }

    /// A walk ended. False when it was not the current one (nothing changes); a failure keeps the
    /// list held and is returned for the box to show.
    pub fn take(
        &mut self,
        ticket: &Ticket,
        result: Result<Listed, String>,
    ) -> Result<bool, String> {
        if !is_current(&mut self.ticket, ticket) {
            return Ok(false);
        }
        self.list = Some(result?);
        Ok(true)
    }

    /// The projects last walked, if any.
    pub fn list(&self) -> Option<&Listed> {
        self.list.as_ref()
    }

    /// Whether a walk is running.
    pub fn listing(&self) -> bool {
        self.ticket.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::files::{FileList, ListedFrom};
    use crate::explorer::finder::FinderKind;

    fn listed(paths: &[&str]) -> Listed {
        let list = FileList {
            folders: Vec::new(),
            paths: paths.iter().map(|p| p.to_string()).collect(),
            from: ListedFrom::Walk,
            partial: false,
        };
        Listed::new(list, FinderKind::Project)
    }

    #[test]
    fn each_opening_walks_once_and_only_the_current_walk_lands() {
        let mut projects = Projects::default();
        assert!(projects.request().is_none(), "not wanted yet");
        projects.want();
        let first = projects.request().expect("a walk");
        projects.want();
        assert!(projects.request().is_none(), "one at a time");
        assert!(projects.is_listing(&first));
        assert_eq!(projects.take(&first, Ok(listed(&["/a"]))), Ok(true));
        assert!(!projects.listing());
        let second = projects.request().expect("wanted while the first ran");
        assert_eq!(projects.take(&first, Ok(listed(&["/b"]))), Ok(false));
        assert_eq!(
            projects.take(&second, Err("denied".into())),
            Err("denied".into())
        );
        let kept = &projects.list().expect("held").search(FinderKind::Project);
        assert_eq!(
            kept.map(|s| s.list.paths.clone()),
            Some(vec!["/a".to_string()])
        );
    }
}
