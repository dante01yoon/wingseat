//! Ending an agent and everything it started, without hitting a process that is not ours.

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

/// Ends `agent` and its descendants. Returns how many are still there.
pub async fn end(agent: &mut Child) -> Result<usize> {
    let Some(pid) = agent.id() else { return Ok(0) };
    let mut family = Family::of(pid as i32).context("the agent has no process entry")?;
    // Children first: a running command must not outlive the agent that would have stopped it.
    family.kill_children();
    family.root.signal(libc::SIGTERM);
    let deadline = Instant::now() + GRACE;
    while agent.try_wait()?.is_none() {
        if Instant::now() > deadline {
            agent.start_kill()?;
        }
        sleep(RESCAN).await;
        family.kill_children();
    }
    for _ in 0..10 {
        family.kill_children();
        if family.left() == 0 {
            break;
        }
        sleep(RESCAN).await;
    }
    Ok(family.left())
}

struct Family {
    root: Process,
    children: BTreeSet<Process>,
    /// Process groups of everyone seen. A child whose parent has died is found by its group.
    groups: BTreeSet<u32>,
}

impl Family {
    fn of(root: i32) -> Option<Self> {
        let root = look_up(root)?;
        Some(Self { root: root.process, children: BTreeSet::new(), groups: [root.group].into() })
    }

    /// Freezes each child as soon as it is found, so it cannot start another while we look for more.
    fn kill_children(&mut self) {
        loop {
            let found = self.find_new(&all());
            if found.is_empty() {
                break;
            }
            for child in found {
                child.process.signal(libc::SIGSTOP);
                self.groups.insert(child.group);
                self.children.insert(child.process);
            }
        }
        self.children.iter().for_each(|child| child.signal(libc::SIGKILL));
    }

    fn find_new(&self, table: &[Entry]) -> Vec<Entry> {
        let is_ours = |entry: &Entry| {
            let has_our_parent = table.iter().any(|parent| {
                parent.process.pid == entry.parent
                    && (parent.process == self.root || self.children.contains(&parent.process))
            });
            let is_our_orphan = entry.parent == 1 && self.groups.contains(&entry.group);
            has_our_parent || is_our_orphan
        };
        let is_new = |entry: &&Entry| {
            entry.process != self.root
                && entry.process.started_us >= self.root.started_us
                && !self.children.contains(&entry.process)
        };
        table.iter().filter(is_new).filter(|entry| is_ours(entry)).copied().collect()
    }

    fn left(&self) -> usize {
        self.children.iter().filter(|child| child.is_alive()).count()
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
        sleep(Duration::from_millis(300)).await;
        assert!(find("^sleep 7654"));
        assert_eq!(end(&mut agent).await.unwrap(), 0);
        sleep(RESCAN * 2).await;
        assert!(!find("^sleep 7654"));
    }
}
