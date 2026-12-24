//! The pairing link as a picture that a phone's camera can read from the terminal.

use std::mem::MaybeUninit;

use qrcode::{Color, EcLevel, QrCode};

/// The empty border that readers need.
const BORDER: usize = 4;

/// `None` if standard output is not a terminal, or one in which the whole code cannot be seen.
pub fn for_this_terminal(link: &str) -> Option<String> {
    let mut size = MaybeUninit::<libc::winsize>::uninit();
    // SAFETY: the call fills the struct whenever it returns 0, and only then do we read it. It fails
    // for anything but a terminal.
    let size = unsafe {
        (libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, size.as_mut_ptr()) == 0)
            .then(|| size.assume_init())?
    };
    // The lowest level of correction gives the smallest code, and a screen has no scratches.
    let code = QrCode::with_error_correction_level(link, EcLevel::L).ok()?;
    let side = code.width() + 2 * BORDER;
    // Two squares in each character, one above the other. The cursor is in the row below.
    let fits = side <= size.ws_col.into() && side.div_ceil(2) < size.ws_row.into();
    fits.then(|| draw(&code, side))
}

fn draw(code: &QrCode, side: usize) -> String {
    // Black and white by number, because a theme may change the colours that have names.
    let color = |x: usize, y: usize| {
        let inside = BORDER..side - BORDER;
        let is_dark =
            inside.contains(&x) && inside.contains(&y) && code[(x - BORDER, y - BORDER)] == Color::Dark;
        if is_dark { 16 } else { 231 }
    };
    let mut drawing = String::new();
    for y in (0..side).step_by(2) {
        for x in 0..side {
            let (top, bottom) = (color(x, y), color(x, y + 1));
            // A full block would leave gaps, because fonts do not always fill the line. The background does.
            let shape = if top == bottom { ' ' } else { '▀' };
            drawing += &format!("\x1b[38;5;{top};48;5;{bottom}m{shape}");
        }
        drawing += "\x1b[0m\n";
    }
    drawing
}
