//! `room(n)` gives a place to write n bytes, `run(op, n)` works on them and says how many bytes came out,
//! `out()` says where they are. src/plugins/mephPrivacy/core.ts is the other side.
use meph_core::{links, photo};
use std::cell::RefCell;

thread_local! {
    static ROOM: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
}

#[unsafe(no_mangle)]
pub extern "C" fn room(size: usize) -> *mut u8 {
    ROOM.with_borrow_mut(|r| {
        *r = vec![0; size];
        r.as_mut_ptr()
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn out() -> *const u8 {
    OUT.with_borrow(|o| o.as_ptr())
}
/// -1: no answer (nothing bad about the link, or a file we can't clean)
#[unsafe(no_mangle)]
pub extern "C" fn run(op: u32) -> i32 {
    let given = ROOM.take();
    let text = || String::from_utf8_lossy(&given);
    let line = |v: links::Verdict| format!("{}\n{}\n{}", v.kind.name(), v.host, v.why);
    let answer = match op {
        0 => links::check(&text()).map(|v| line(v).into_bytes()),
        1 => Some(links::clean(&text()).into_bytes()),
        2 => Some(links::find_flagged(&text()).into_iter().map(line).collect::<Vec<_>>().join("\n").into_bytes()),
        // how many things were taken out, then the picture
        3 => photo::clean(&given).map(|c| [&c.removed.to_le_bytes()[..], &c.bytes].concat()),
        _ => None,
    };
    let size = answer.as_ref().map_or(-1, |a| a.len() as i32);
    OUT.set(answer.unwrap_or_default());
    size
}
