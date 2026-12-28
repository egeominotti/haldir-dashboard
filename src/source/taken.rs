//! What Haldir works with. Its file tells only what it would do if it read it now: a change that it
//! has not read yet, or a mistake, must not look like the state of the node.

use super::probe::Facts;

/// What Haldir says about how often it read its file again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reloads {
    /// It did not answer.
    Unknown,
    /// Its metrics are off, so it never tells.
    Hidden,
    Count(u64),
}

/// The facts of when Haldir last read its file, as far as it was seen from here.
#[derive(Debug)]
pub struct Taken {
    facts: Facts,
    reloads: Option<u64>,
}

impl Taken {
    /// Puts what Haldir works with in what was just `read`. Its count of reloads has to be older than
    /// that: one that comes in between is noticed the next time.
    /// The policies that end programs, for the Haldir that runs.
    pub fn kills(&self) -> Vec<String> {
        self.facts.kills.clone()
    }

    pub fn settle(known: &mut Option<Self>, read: Facts, reloads: Reloads) -> Facts {
        let count = match reloads {
            Reloads::Count(count) => Some(count),
            Reloads::Unknown | Reloads::Hidden => None,
        };
        let good = read.broken.is_none();
        let Some(taken) = known.as_mut().filter(|taken| {
            // Another process has read all of it, and one that cannot be recognized may have.
            !good || (read.run.is_some() && read.run == taken.facts.run)
        }) else {
            if good {
                *known = Some(Self { facts: read.clone(), reloads: count });
            }
            return read;
        };
        let again = match reloads {
            Reloads::Unknown => false,
            Reloads::Hidden => true,
            // Never, so not since the first look either.
            Reloads::Count(0) => false,
            Reloads::Count(count) => taken.reloads != Some(count),
        };
        if good && again {
            // The rest needs a restart.
            taken.facts.shadow = read.shadow;
            taken.facts.allowlist.clone_from(&read.allowlist);
        }
        if good && count.is_some() {
            taken.reloads = count;
        }
        let of = taken.facts.clone();
        let mut now = Facts {
            mode: of.mode,
            shadow: of.shadow,
            admin: of.admin,
            audit: of.audit,
            peer_urls: of.peer_urls,
            allowlist: of.allowlist,
            kills: of.kills,
            ..read.clone()
        };
        now.unread = good && reloads != Reloads::Unknown && now != read;
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(run: u64, shadow: bool, port: u16) -> Facts {
        Facts {
            version: None,
            supported: true,
            mode: Some("inline".into()),
            shadow: Some(shadow),
            admin: ([127, 0, 0, 1], port).into(),
            audit: None,
            peer_urls: Vec::new(),
            allowlist: Vec::new(),
            kills: Vec::new(),
            service_since: None,
            run: Some(run),
            same: None,
            dead_letters: None,
            clock: None,
            clock_ahead: None,
            broken: None,
            unread: false,
            disk: None,
            restarts: None,
        }
    }

    #[test]
    fn a_change_counts_once_haldir_has_read_it() {
        let mut known = None;
        let mut settle = |read, reloads| {
            let now = Taken::settle(&mut known, read, reloads);
            (now.shadow, now.admin.port(), now.unread)
        };
        let (of, on) = (Some(false), Some(true));
        assert_eq!(settle(file(1, false, 1), Reloads::Unknown), (of, 1, false));
        assert_eq!(settle(file(1, false, 1), Reloads::Count(4)), (of, 1, false));
        assert_eq!(settle(file(1, true, 2), Reloads::Count(4)), (of, 1, true), "only written");
        assert_eq!(settle(file(1, true, 2), Reloads::Unknown), (of, 1, false));
        assert_eq!(settle(file(1, true, 2), Reloads::Count(5)), (on, 1, true), "the port needs a restart");
        assert_eq!(settle(file(2, true, 2), Reloads::Count(0)), (on, 2, false));
        assert_eq!(settle(file(2, false, 2), Reloads::Hidden), (of, 2, false), "it cannot tell");
        // Changed right after the first look, before Haldir could be asked for its count.
        assert_eq!(settle(file(3, false, 1), Reloads::Unknown), (of, 1, false));
        assert_eq!(settle(file(3, true, 1), Reloads::Count(0)), (of, 1, true));
        assert_eq!(settle(file(3, true, 1), Reloads::Count(1)), (on, 1, false));
    }

    #[test]
    fn a_file_with_a_mistake_changes_nothing() {
        let mut known = None;
        let broken = |run| Facts { broken: Some("line 3".into()), mode: None, ..file(run, false, 9090) };
        assert_eq!(Taken::settle(&mut known, broken(1), Reloads::Count(0)).mode, None);
        assert!(known.is_none(), "nothing better is known");
        Taken::settle(&mut known, file(1, true, 1), Reloads::Count(0));
        for reloads in [Reloads::Count(0), Reloads::Count(1), Reloads::Hidden] {
            let now = Taken::settle(&mut known, broken(1), reloads);
            assert_eq!((now.shadow, now.admin.port(), now.unread), (Some(true), 1, false));
            assert_eq!((now.mode.as_deref(), now.broken.as_deref()), (Some("inline"), Some("line 3")));
        }
        // Repaired in another way, and read again.
        assert_eq!(Taken::settle(&mut known, file(1, false, 1), Reloads::Count(2)).shadow, Some(false));
    }

    #[test]
    fn without_a_way_to_know_the_file_is_believed() {
        let mut known = None;
        let unknown = |shadow| Facts { run: None, ..file(0, shadow, 1) };
        Taken::settle(&mut known, unknown(false), Reloads::Count(0));
        assert_eq!(Taken::settle(&mut known, unknown(true), Reloads::Count(0)).shadow, Some(true));
    }
}
