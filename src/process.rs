//! Ending an agent and everything it started, without hitting a process that is not ours.
//!
//! Only descent proves that a process belongs to the agent: we saw it while its parent was there and
//! was ours. That proof is gone once the parent has died, so we keep looking while the agent runs. A
//! process group proves nothing, because the agent shares its first one with whatever else the
//! terminal started. It must, or Ctrl-C and Ctrl-Z would stop working. A stray in such a group is
//! counted and left alone.

use std::collections::BTreeSet;
use std::io;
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

/// The start time of another user's process. It says nothing about who that is, so such a process is
/// only ever counted: never signalled, and no proof that its children are ours.
const UNKNOWN: u64 = 0;

#[derive(Debug, Clone, Copy)]
struct Entry {
    process: Process,
    parent: i32,
    group: u32,
}

impl Process {
    /// An error if we cannot tell.
    fn is_alive(self) -> io::Result<bool> {
        match look_up(self.pid)? {
            Some(found) if [self.started_us, found.process.started_us].contains(&UNKNOWN) => {
                Err(io::ErrorKind::PermissionDenied.into())
            }
            found => Ok(found.is_some_and(|entry| entry.process == self)),
        }
    }

    fn may_be_alive(self) -> bool {
        self.is_alive().unwrap_or(true)
    }

    /// Checks the identity right before the signal. macOS has no way to make the two one step.
    fn signal(self, signal: i32) {
        if self.is_alive().is_ok_and(|is_alive| is_alive) {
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
    /// We could not see every process at some point, so one of ours may have escaped. Stays set.
    is_unsure: bool,
}

impl Family {
    pub fn of(agent: &Child) -> Result<Self> {
        let root = agent
            .id()
            .map(|pid| look_up(pid as i32))
            .transpose()?
            .flatten()
            .context("the agent has no process entry")?;
        let groups = [root.group].into();
        Ok(Self { root: root.process, children: BTreeSet::new(), groups, is_unsure: false })
    }

    /// Remembers new descendants. Call it often: who has lost their parent by then stays unknown.
    pub fn look(&mut self) {
        self.meet(|_| {});
        self.children.retain(|child| child.may_be_alive());
    }

    /// Ends `agent` and its descendants. Returns how many processes may still be there.
    pub async fn end(&mut self, agent: &mut Child) -> Result<usize> {
        // Children first: a running command must not outlive the agent that would have stopped it.
        self.kill_children();
        self.root.signal(libc::SIGTERM);
        let deadline = Instant::now() + GRACE;
        while agent.try_wait()?.is_none() {
            if Instant::now() > deadline {
                // Frozen first, or a child it starts between the last look and its end gets away.
                self.root.signal(libc::SIGSTOP);
                self.kill_children();
                agent.start_kill()?;
            }
            sleep(RESCAN).await;
            self.kill_children();
        }
        self.kill_children();
        Ok(self.outlast().await)
    }

    /// Gives everyone a moment to finish after the agent. Returns how many may still be there.
    pub async fn outlast(&mut self) -> usize {
        for _ in 0..10 {
            if self.left() == 0 {
                break;
            }
            sleep(RESCAN).await;
        }
        self.left()
    }

    /// Descendants that are still there, strays that may be ours, and one more if we are not sure.
    fn left(&mut self) -> usize {
        let table = self.everyone();
        let known = self.children.iter().filter(|child| child.may_be_alive()).count();
        known + self.strays(&table).count() + usize::from(self.is_unsure)
    }

    fn everyone(&mut self) -> Vec<Entry> {
        let (table, is_complete) = table(all_pids(), look_up);
        self.is_unsure |= !is_complete;
        table
    }

    /// Freezes each child as soon as it is found, so it cannot start another while we look for more.
    fn kill_children(&mut self) {
        self.meet(|child| child.signal(libc::SIGSTOP));
        self.children.iter().for_each(|child| child.signal(libc::SIGKILL));
    }

    fn meet(&mut self, greet: impl Fn(Process)) {
        loop {
            let table = self.everyone();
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
            table.iter().any(|parent| {
                parent.process.pid == entry.parent
                    && parent.process.started_us != UNKNOWN
                    && self.has(parent.process)
            })
        };
        table.iter().filter(|entry| !self.has(entry.process) && is_ours(entry)).copied().collect()
    }

    /// Orphans who are in one of our groups, and may have come from the agent or not.
    fn strays<'a>(&'a self, table: &'a [Entry]) -> impl Iterator<Item = &'a Entry> {
        table.iter().filter(|entry| {
            entry.parent == 1
                && self.groups.contains(&entry.group)
                && (entry.process.started_us >= self.root.started_us || entry.process.started_us == UNKNOWN)
                && !self.has(entry.process)
        })
    }

    fn has(&self, process: Process) -> bool {
        process == self.root || self.children.contains(&process)
    }
}

fn all_pids() -> io::Result<Vec<i32>> {
    let mut pids = vec![0i32; 1024];
    loop {
        // SAFETY: the size is that of the buffer, which outlives the call.
        let count = unsafe {
            libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(pids.as_slice()) as libc::c_int)
        };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        if (count as usize) < pids.len() {
            pids.truncate(count as usize);
            return Ok(pids);
        }
        pids.resize(pids.len() * 2, 0);
    }
}

/// Who could be found, and whether that is everyone.
fn table(
    pids: io::Result<Vec<i32>>,
    look_up: impl Fn(i32) -> io::Result<Option<Entry>>,
) -> (Vec<Entry>, bool) {
    let is_listed = pids.is_ok();
    let found: Vec<_> = pids.unwrap_or_default().into_iter().map(look_up).collect();
    let is_complete = is_listed && found.iter().all(Result::is_ok);
    (found.into_iter().flatten().flatten().collect(), is_complete)
}

/// `None` if there is no such process or it has ended.
fn look_up(pid: i32) -> io::Result<Option<Entry>> {
    let found = match ask::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO) {
        Ok(info) => (info.pbi_status != libc::SZOMB).then(|| Entry {
            process: Process { pid, started_us: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec },
            parent: info.pbi_ppid as i32,
            group: info.pbi_pgid,
        }),
        // Another user's, such as `sudo`. We can neither signal it nor learn when it started.
        Err(error) if error.raw_os_error() == Some(libc::EPERM) => {
            match ask::<libc::proc_bsdshortinfo>(pid, libc::PROC_PIDT_SHORTBSDINFO) {
                Ok(info) => (info.pbsi_status != libc::SZOMB).then_some(Entry {
                    process: Process { pid, started_us: UNKNOWN },
                    parent: info.pbsi_ppid as i32,
                    group: info.pbsi_pgid,
                }),
                Err(error) => return gone(error),
            }
        }
        Err(error) => return gone(error),
    };
    Ok(found)
}

fn gone(error: io::Error) -> io::Result<Option<Entry>> {
    if error.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(error) }
}

/// `T` must be the plain C struct that `flavor` fills.
fn ask<T>(pid: i32, flavor: libc::c_int) -> io::Result<T> {
    let size = size_of::<T>() as libc::c_int;
    // SAFETY: the structs are plain integers, for which zero is valid, and the size passed is their own.
    unsafe {
        let mut info: T = std::mem::zeroed();
        match libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size) {
            written if written == size => Ok(info),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    fn shell(script: &str) -> Child {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.spawn().unwrap()
    }

    /// The process whose id the script printed next.
    async fn printed(agent: &mut Child) -> Process {
        let mut digits = String::new();
        while let Ok(byte @ b'0'..=b'9') = agent.stdout.as_mut().unwrap().read_u8().await {
            digits.push(byte.into());
        }
        look_up(digits.parse().unwrap()).unwrap().unwrap().process
    }

    #[tokio::test]
    async fn a_reused_process_id_is_left_alone() {
        let mut bystander = shell("sleep 5");
        let real = look_up(bystander.id().unwrap() as i32).unwrap().unwrap().process;
        let earlier = Process { started_us: real.started_us - 1, ..real };
        earlier.signal(libc::SIGKILL);
        sleep(RESCAN).await;
        assert!(bystander.try_wait().unwrap().is_none());
        assert!(real.is_alive().unwrap() && !earlier.is_alive().unwrap());
    }

    #[tokio::test]
    async fn children_born_during_the_shutdown_end_too() {
        // Ignores SIGTERM and keeps starting children in groups of their own.
        let script = "set -m; trap '' TERM; while :; do sleep 5 >&- & echo $!; sleep 0.02; done";
        let mut agent = shell(script);
        let mut family = Family::of(&agent).unwrap();
        let first = printed(&mut agent).await;
        sleep(Duration::from_millis(300)).await;
        assert!(first.is_alive().unwrap());
        assert_eq!(family.end(&mut agent).await.unwrap(), 0);
        assert!(!first.is_alive().unwrap());
        let mut later = String::new();
        agent.stdout.take().unwrap().read_to_string(&mut later).await.unwrap();
        assert!(later.lines().count() > 3);
        for pid in later.lines() {
            assert!(look_up(pid.parse().unwrap()).unwrap().is_none(), "{pid} is left");
        }
    }

    #[test]
    fn what_we_could_not_see_is_not_taken_for_gone() {
        let denied = || io::Error::from_raw_os_error(libc::EIO);
        let check = |pids, look_up: fn(i32) -> io::Result<Option<Entry>>| {
            let (found, is_complete) = table(pids, look_up);
            (found.len(), is_complete)
        };
        assert_eq!(check(Ok(vec![7]), |_| Ok(None)), (0, true), "it ended meanwhile");
        assert_eq!(check(Ok(vec![7]), |_| Err(io::Error::from_raw_os_error(libc::EIO))), (0, false));
        assert_eq!(check(Err(denied()), |_| Ok(None)), (0, false));
        assert!(gone(io::Error::from_raw_os_error(libc::ESRCH)).unwrap().is_none());
        assert!(gone(denied()).is_err());

        // Nobody else has this start time, so nothing but the doubt is counted.
        let root = Process { pid: 0, started_us: u64::MAX };
        let family =
            |is_unsure| Family { root, children: BTreeSet::new(), groups: BTreeSet::new(), is_unsure };
        assert_eq!((family(false).left(), family(true).left()), (0, 1));
    }

    #[test]
    fn another_users_process_is_seen_too() {
        let launchd = look_up(1).unwrap().unwrap();
        assert_eq!((launchd.process.started_us, launchd.parent), (UNKNOWN, 0));
        assert!(table(all_pids(), look_up).1, "nothing else goes wrong on a healthy Mac");
    }

    /// Its id may have been reused, and nothing would show that.
    #[test]
    fn a_process_of_unknown_identity_is_counted_and_never_signalled() {
        let launchd = look_up(1).unwrap().unwrap().process;
        let became_ours = Process { pid: std::process::id() as i32, started_us: UNKNOWN };
        for unknown in [launchd, Process { started_us: 5, ..launchd }, became_ours] {
            // `signal` needs a clear yes.
            assert!(unknown.is_alive().is_err(), "{unknown:?}");
            assert!(unknown.may_be_alive());
        }

        let root = Process { pid: 0, started_us: u64::MAX };
        let mut family =
            Family { root, children: [launchd].into(), groups: BTreeSet::new(), is_unsure: false };
        assert_eq!(family.left(), 1);
        family.look();
        assert_eq!(family.children, [launchd].into(), "launchd's children are not taken for ours");
    }

    #[test]
    fn an_orphan_in_our_group_is_reported_and_not_taken_for_ours() {
        let root = Process { pid: 100, started_us: 10 };
        let mut family = Family { root, children: BTreeSet::new(), groups: [20].into(), is_unsure: false };
        let entry = |pid, parent, group| Entry { process: Process { pid, started_us: 11 }, parent, group };
        let table = [
            entry(101, 1, 20),
            entry(102, 100, 20),
            entry(103, 1, 30),
            Entry { process: root, parent: 50, group: 20 },
            Entry { process: Process { pid: 104, started_us: 9 }, parent: 1, group: 20 },
            Entry { process: Process { pid: 105, started_us: UNKNOWN }, parent: 1, group: 20 },
        ];
        let pids = |found: Vec<&Entry>| found.iter().map(|entry| entry.process.pid).collect::<Vec<_>>();
        assert_eq!(pids(family.find_new(&table).iter().collect()), [102]);
        assert_eq!(pids(family.strays(&table).collect()), [101, 105]);
        family.children.insert(table[0].process);
        assert_eq!(family.strays(&table).count(), 1, "we knew this one before its parent died");
    }

    #[tokio::test]
    async fn a_command_that_lost_its_parent_ends_only_if_we_had_met_it() {
        // The inner shell leaves its command behind in a group of its own, like a server put in the
        // background.
        for looks in [true, false] {
            let mut agent = shell("(set -m; sleep 600 >&- & echo $!; read line); sleep 600");
            let mut family = Family::of(&agent).unwrap();
            let left_behind = printed(&mut agent).await;
            if looks {
                family.look();
            }
            // Only now may the inner shell leave.
            agent.stdin.as_mut().unwrap().write_all(b"\n").await.unwrap();
            while look_up(left_behind.pid).unwrap().expect("nobody ended it yet").parent != 1 {
                sleep(RESCAN).await;
            }
            family.end(&mut agent).await.unwrap();
            let is_alive = left_behind.is_alive().unwrap();
            left_behind.signal(libc::SIGKILL);
            assert_eq!(is_alive, !looks);
        }
    }
}
