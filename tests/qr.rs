//! The code that the host prints next to a pairing link, read back like a camera would.

#[allow(dead_code, reason = "shared with tests/safety.rs, which uses all of it")]
mod common;

use std::net::UdpSocket;
use std::process::Stdio;
use std::time::Duration;

use common::*;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader, Lines};
use tokio::process::Command;
use tokio::time::timeout;

const LOOPBACK: &str = "127.0.0.1:0";
/// The code has 41 columns and 21 rows, and the cursor needs one more.
const JUST_ENOUGH: &str = "cols 41 rows 22";

/// An address of this Mac that other devices could reach. A test-pattern host listens there for a moment.
fn on_the_network() -> String {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    // Sends nothing. It only picks the interface.
    socket.connect("10.255.255.255:9").expect("this test needs a network");
    format!("{}:0", socket.local_addr().unwrap().ip())
}

/// The first link and what follows it, up to the link that Ctrl-\ asks for.
async fn read(output: impl AsyncRead + Unpin, renew: impl AsyncFnOnce()) -> (String, Vec<String>) {
    let mut lines = BufReader::new(output).lines();
    let (link, _) = next(&mut lines).await;
    renew().await;
    (link, next(&mut lines).await.1)
}

async fn next(lines: &mut Lines<impl AsyncBufReadExt + Unpin>) -> (String, Vec<String>) {
    let mut before = Vec::new();
    loop {
        let line = timeout(Duration::from_secs(5), lines.next_line()).await.expect("a link");
        let line = line.unwrap().expect("the host goes on");
        match line.split_once("browser: ") {
            Some((_, link)) => return (link.into(), before),
            None => before.push(line),
        }
    }
}

async fn in_a_terminal(size: &str, listen: &str) -> (String, Vec<String>) {
    let host = format!("stty {size} && exec \"$@\"");
    let mut terminal = Command::new("/usr/bin/script")
        .args(["-q", "/dev/null", "/bin/sh", "-c", &host, "sh", WINGSEAT, "host", "--socket"])
        .arg(fresh_socket())
        .args(["--listen", listen, "--test-pattern"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut keyboard = terminal.stdin.take().unwrap();
    read(terminal.stdout.take().unwrap(), async || keyboard.write_all(b"\x1c").await.unwrap()).await
}

/// The squares in a printed line, upper and lower, or nothing if it is another line.
fn squares(line: &str) -> Option<Vec<[u8; 2]>> {
    let luma = |color: &str| match color {
        "16" => 0,
        "231" => 255,
        other => panic!("{other} is not a fixed black or white"),
    };
    let cells = line.strip_prefix("\x1b[38;5;")?.strip_suffix("\x1b[0m")?.split("\x1b[38;5;");
    let cells = cells.map(|cell| {
        let (colors, shape) = cell.split_once('m').unwrap();
        let (front, back) = colors.split_once(";48;5;").unwrap();
        match shape {
            " " => [luma(back); 2],
            "▀" => [luma(front), luma(back)],
            other => panic!("{other:?} in the code"),
        }
    });
    Some(cells.collect())
}

/// A photo of the terminal. Its own background is all around the code.
fn read_code(printed: &[String], background: u8) -> String {
    const MARGIN: usize = 3;
    const PIXELS: usize = 4;
    let code: Vec<_> = printed.iter().filter_map(|line| squares(line)).collect();
    let side = (code[0].len() + 2 * MARGIN) * PIXELS;
    let luma = |x: usize, y: usize| {
        let (x, y) = ((x / PIXELS).wrapping_sub(MARGIN), (y / PIXELS).wrapping_sub(MARGIN));
        code.get(y / 2).and_then(|row| row.get(x)).map_or(background, |cell| cell[y % 2])
    };
    let mut photo = rqrr::PreparedImage::prepare_from_greyscale(side, side, luma);
    let found = photo.detect_grids();
    assert_eq!(found.len(), 1);
    found[0].decode().unwrap().1
}

#[tokio::test]
async fn the_code_is_the_link_on_dark_and_light_terminals() {
    let (link, printed) = in_a_terminal(JUST_ENOUGH, &on_the_network()).await;
    assert_eq!(Link::parse(&link).token.len(), 43);
    for background in [0, 40, 230, 255] {
        assert_eq!(read_code(&printed, background), link, "on {background}");
    }
}

#[tokio::test]
async fn no_code_where_it_is_of_no_use() {
    let network = on_the_network();
    for (size, listen) in [
        ("cols 40 rows 22", &*network),
        ("cols 41 rows 21", &network),
        ("cols 0 rows 0", &network),
        ("cols 80 rows 50", LOOPBACK),
    ] {
        let (_, printed) = in_a_terminal(size, listen).await;
        assert!(!printed.iter().any(|line| line.contains('\x1b')), "{size}: {printed:?}");
    }

    let mut host = Command::new(WINGSEAT)
        .args(["host", "--socket"])
        .arg(fresh_socket())
        .args(["--listen", &network, "--test-pattern"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (output, pid) = (host.stdout.take().unwrap(), host.id().unwrap() as i32);
    // SAFETY: plain system call on a child that has not been waited for.
    let quit = async || assert_eq!(unsafe { libc::kill(pid, libc::SIGQUIT) }, 0);
    let (_, printed) = read(output, quit).await;
    assert_eq!(printed, Vec::<String>::new(), "a file or a pipe gets the link alone");
}
