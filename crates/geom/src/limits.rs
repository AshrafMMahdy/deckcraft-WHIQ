//! WHIQ (item 26 rule 5, item 76): a bound kept against damaged or hostile files, or against runaway work, is SAID when it is hit.
//!
//! The code that stops at a bound records it here; the MCP server takes the records after each call and puts them in that call's
//! answer (`warnings`), and the desktop app shows them with the notice of the work that hit them. One record per bound (a second hit
//! of the same bound counts), so what is kept is as long as the list of bounds, never more, whether anyone takes it or not.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Mutex;

type Record = BTreeMap<&'static str, (String, u64)>;

static HIT: Mutex<Record> = Mutex::new(BTreeMap::new());

thread_local! {
    /// The records of the work in hand on this thread ([`scoped`]): a job on its own thread keeps its own, so its bounds are said in
    /// its own result and never land on another call's answer (item 76 review).
    static SCOPES: RefCell<Vec<Record>> = const { RefCell::new(Vec::new()) };
}

fn record(m: &mut Record, key: &'static str, said: impl FnOnce() -> String) {
    match m.get_mut(key) {
        Some((_, n)) => *n += 1,
        None => {
            m.insert(key, (said(), 1));
        }
    }
}

/// Record that the bound `key` was hit; `said` words it (what was left out, the number, why the bound is there). Inside [`scoped`]
/// work it is that work's; otherwise the process's, which [`take`] gives.
pub fn hit(key: &'static str, said: impl FnOnce() -> String) {
    let mut said = Some(said);
    let in_scope = SCOPES.with(|s| match s.borrow_mut().last_mut() {
        Some(m) => {
            record(m, key, || said.take().map(|f| f()).unwrap_or_default());
            true
        }
        None => false,
    });
    if let (false, Some(said)) = (in_scope, said) {
        record(&mut HIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner), key, said);
    }
}

/// Run `f` with its own record: the bounds it hits on this thread, worded (as [`take`] words them), beside its result.
pub fn scoped<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            SCOPES.with(|s| s.borrow_mut().pop());
        }
    }
    SCOPES.with(|s| s.borrow_mut().push(BTreeMap::new()));
    let pop = Pop;
    let r = f();
    let m = SCOPES.with(|s| s.borrow_mut().last_mut().map(std::mem::take)).unwrap_or_default();
    drop(pop);
    (r, worded(m))
}

fn worded(m: Record) -> Vec<String> {
    m.into_values().map(|(s, n)| if n > 1 { format!("{s} ({n} times)") } else { s }).collect()
}

/// [`hit`] for the commonest bound: `what` (plural, e.g. "hatch boundary loops of one hatch") past `max` were left out.
pub fn left_out(key: &'static str, what: &'static str, max: usize) {
    hit(key, || format!("{what} past {} were left out (a bound against damaged files and runaway work)", thousands(max)));
}

/// `n` with a comma every three digits, as the answers write numbers.
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The bounds hit outside [`scoped`] work since the last take, worded, and forgotten.
pub fn take() -> Vec<String> {
    let mut m = HIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    worded(std::mem::take(&mut *m))
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_record_per_bound_counted_and_taken_once() {
        let _ = super::take();
        super::hit("test.a", || "bound A reached".into());
        super::hit("test.a", unreachable_text);
        super::hit("test.b", || "bound B reached".into());
        let t = super::take();
        assert!(t.contains(&"bound A reached (2 times)".to_string()), "{t:?}");
        assert!(t.contains(&"bound B reached".to_string()), "{t:?}");
        assert!(super::take().iter().all(|s| !s.starts_with("bound ")));
    }
    #[test]
    fn scoped_work_keeps_its_own_record() {
        let ((), inner) = super::scoped(|| {
            super::hit("test.scoped", || "bound S reached".into());
            super::hit("test.scoped", unreachable_text);
        });
        assert_eq!(inner, vec!["bound S reached (2 times)".to_string()]);
        assert!(super::take().iter().all(|s| !s.starts_with("bound S")));
        // Another thread's scoped work never reaches this thread's record.
        let other = std::thread::spawn(|| super::scoped(|| super::hit("test.other", || "bound O reached".into())).1).join().unwrap();
        assert_eq!(other, vec!["bound O reached".to_string()]);
        assert!(super::take().iter().all(|s| !s.starts_with("bound O")));
    }
    fn unreachable_text() -> String {
        String::from("worded twice")
    }
}
