//! Ending an agent and everything it started, without hitting a process that is not ours.
//!
//! Only descent proves that a process belongs to the agent: we saw it while its parent was there and
//! was ours. That proof is gone once the parent has died, so we keep looking while the agent runs. A
//! process group proves nothing, because the agent shares its first one with whatever else the
//! terminal started. It must, or Ctrl-C and Ctrl-Z would stop working. A stray in such a group is
//! counted and left alone.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::process::Child;
use tokio::time::{Instant, sleep};

/// How long the agent gets to restore the terminal and exit by itself.
const GRACE: Duration = Duration::from_secs(2);
const RESCAN: Duration = Duration::from_millis(50);

/// A process id alone may have been reused by the time we act on it. With its start time it is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Process {
    pid: i32,
    started_us: u64,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    process: Process,
    parent: i32,
    group: u32,
}

impl Process {
    fn is_alive(self) -> bool {
        look_up(self.pid).is_some_and(|entry| entry.process == self)
    }

    /// Checks the identity right before the signal. macOS has no way to make the two one step.
    fn signal(self, signal: i32) {
        if self.is_alive() {
            // SAFETY: plain system call. The process may already be gone, which is fine.
            unsafe { libc::kill(self.pid, signal) };
        }
    }
}

/// The agent and everyone we know to descend from it.
pub struct Family {
    root: Process,
    children: BTreeSet<Process>,
    /// Process groups in which we have seen any of them.
    groups: BTreeSet<u32>,
}

impl Family {
    pub fn of(agent: &Child) -> Result<Self> {
        let root =
            agent.id().and_then(|pid| look_up(pid as i32)).context("the agent has no process entry")?;
        Ok(Self { root: root.process, children: BTreeSet::new(), groups: [root.group].into() })
    }

    /// Remembers new descendants. Call it often: who has lost their parent by then stays unknown.
    pub fn look(&mut self) {
        self.meet(|_| {});
        self.children.retain(|child| child.is_alive());
    }

    /// Ends `agent` and its descendants. Returns how many processes may still be there.
    pub async fn end(&mut self, agent: &mut Child) -> Result<usize> {
        // Children first: a running command must not outlive the agent that would have stopped it.
        self.kill_children();
        self.root.signal(libc::SIGTERM);
        let deadline = Instant::now() + GRACE;
        while agent.try_wait()?.is_none() {
            if Instant::now() > deadline {
                agent.start_kill()?;
            }
            sleep(RESCAN).await;
            self.kill_children();
        }
        self.kill_children();
        Ok(self.outlast().await)
    }

    /// Gives everyone a moment to finish after the agent. Returns how many may still be there.
    pub async fn outlast(&self) -> usize {
        for _ in 0..10 {
            if self.left() == 0 {
                break;
            }
            sleep(RESCAN).await;
        }
        self.left()
    }

    /// Descendants that are still there, and strays that may be.
    fn left(&self) -> usize {
        let known = self.children.iter().filter(|child| child.is_alive()).count();
        known + self.strays(&all()).count()
    }

    /// Freezes each child as soon as it is found, so it cannot start another while we look for more.
    fn kill_children(&mut self) {
        self.meet(|child| child.signal(libc::SIGSTOP));
        self.children.iter().for_each(|child| child.signal(libc::SIGKILL));
    }

    fn meet(&mut self, greet: impl Fn(Process)) {
        loop {
            let table = all();
            // A group's number is free for reuse once the group is empty.
            self.groups.retain(|group| table.iter().any(|entry| entry.group == *group));
            let found = self.find_new(&table);
            if found.is_empty() {
                break;
            }
            for child in found {
                greet(child.process);
                self.groups.insert(child.group);
                self.children.insert(child.process);
            }
        }
    }

    fn find_new(&self, table: &[Entry]) -> Vec<Entry> {
        let is_ours = |entry: &Entry| {
            table.iter().any(|parent| parent.process.pid == entry.parent && self.has(parent.process))
        };
        table.iter().filter(|entry| !self.has(entry.process) && is_ours(entry)).copied().collect()
    }

    /// Orphans who are in one of our groups, and may have come from the agent or not.
    fn strays<'a>(&'a self, table: &'a [Entry]) -> impl Iterator<Item = &'a Entry> {
        table.iter().filter(|entry| {
            entry.parent == 1
                && self.groups.contains(&entry.group)
                && entry.process.started_us >= self.root.started_us
                && !self.has(entry.process)
        })
    }

    fn has(&self, process: Process) -> bool {
        process == self.root || self.children.contains(&process)
    }
}

fn all() -> Vec<Entry> {
    let mut pids = vec![0i32; 1024];
    loop {
        // SAFETY: the size is that of the buffer, which outlives the call.
        let count = unsafe {
            libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(pids.as_slice()) as libc::c_int)
        };
        let count = count.max(0) as usize;
        if count < pids.len() {
            pids.truncate(count);
            return pids.into_iter().filter_map(look_up).collect();
        }
        pids.resize(pids.len() * 2, 0);
    }
}

/// `None` if there is no such process, it has ended, or it belongs to another user.
fn look_up(pid: i32) -> Option<Entry> {
    // SAFETY: the struct is plain integers, for which zero is valid, and the size passed is its own.
    let (info, written) = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = size_of_val(&info) as libc::c_int;
        let written = libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
        (info, written == size)
    };
    (written && info.pbi_status != libc::SZOMB).then(|| Entry {
        process: Process { pid, started_us: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec },
        parent: info.pbi_ppid as i32,
        group: info.pbi_pgid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::process::Command;

    fn shell(script: &str) -> Child {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).process_group(0).stdout(Stdio::null()).kill_on_drop(true);
        command.spawn().unwrap()
    }

    fn find(marker: &str) -> bool {
        let found = std::process::Command::new("pgrep").args(["-f", marker]).output().unwrap();
        !found.stdout.is_empty()
    }

    #[tokio::test]
    async fn a_reused_process_id_is_left_alone() {
        let mut bystander = shell("sleep 5");
        let real = look_up(bystander.id().unwrap() as i32).unwrap().process;
        let earlier = Process { started_us: real.started_us - 1, ..real };
        earlier.signal(libc::SIGKILL);
        sleep(RESCAN).await;
        assert!(bystander.try_wait().unwrap().is_none());
        assert!(real.is_alive() && !earlier.is_alive());
    }

    #[tokio::test]
    async fn children_born_during_the_shutdown_end_too() {
        // Ignores SIGTERM and keeps starting children in groups of their own.
        let script = "set -m; trap '' TERM; while :; do sleep 7654 & sleep 0.02; done";
        let mut agent = shell(script);
        let mut family = Family::of(&agent).unwrap();
        sleep(Duration::from_millis(300)).await;
        assert!(find("^sleep 7654"));
        assert_eq!(family.end(&mut agent).await.unwrap(), 0);
        sleep(RESCAN * 2).await;
        assert!(!find("^sleep 7654"));
    }

    #[test]
    fn an_orphan_in_our_group_is_reported_and_not_taken_for_ours() {
        let root = Process { pid: 100, started_us: 10 };
        let mut family = Family { root, children: BTreeSet::new(), groups: [20].into() };
        let entry = |pid, parent, group| Entry { process: Process { pid, started_us: 11 }, parent, group };
        let table = [
            entry(101, 1, 20),
            entry(102, 100, 20),
            entry(103, 1, 30),
            Entry { process: root, parent: 50, group: 20 },
        ];
        let pids = |found: Vec<&Entry>| found.iter().map(|entry| entry.process.pid).collect::<Vec<_>>();
        assert_eq!(pids(family.find_new(&table).iter().collect()), [102]);
        assert_eq!(pids(family.strays(&table).collect()), [101]);
        family.children.insert(table[0].process);
        assert_eq!(family.strays(&table).count(), 0, "we knew this one before its parent died");
    }

    #[tokio::test]
    async fn a_command_that_lost_its_parent_ends_only_if_we_had_met_it() {
        // The inner shell leaves its command behind in a group of its own, like a server put in the
        // background.
        let script = |mark: u32| format!("(set -m; sleep {mark} & sleep 0.4); sleep 9");
        for (mark, looks) in [(7655, true), (7656, false)] {
            let mut agent = shell(&script(mark));
            let mut family = Family::of(&agent).unwrap();
            sleep(Duration::from_millis(200)).await;
            if looks {
                family.look();
            }
            sleep(Duration::from_millis(500)).await;
            family.end(&mut agent).await.unwrap();
            sleep(RESCAN).await;
            let marker = format!("^sleep {mark}");
            assert_eq!(find(&marker), !looks);
            let _ = std::process::Command::new("pkill").args(["-f", &marker]).status();
        }
    }
}
