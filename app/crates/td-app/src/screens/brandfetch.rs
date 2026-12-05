//! Brandfetch logos: their row in the Integrations list and their page, fed from the Companion's
//! `BrandfetchSession`. The session holds every rule and runs each operation, the key test's
//! network call included, on a blocking worker. This module only maps its view to the
//! `Brandfetch` global and sends the page's callbacks back as operations.
//!
//! The API key goes from the page's field straight into an [`ApiKey`] and on to the session; the
//! view only says whether one is saved, so no property of the window ever holds it.
use super::{Screens, integrations::KEYCHAIN, wake};
use crate::{AppWindow, Brandfetch};
use slint::{ComponentHandle, SharedString};
use std::{
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use td_companion::{
    companion::Handle,
    features::brandfetch::{
        ApiKey, BrandfetchError, BrandfetchSession, BrandfetchView, KeyTestResult, Operation,
        Problem,
    },
};
use td_core::app_dirs::Dirs;

/// What the row and the page say about Brandfetch while nothing needs doing.
const ABOUT: &str = "Brand logos in the icon picker, with your own Brandfetch keys.";

/// How the last operation this window started ended. Kept from its own result, so two
/// failures in a row with the same words are still two outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Outcome {
    operation: Operation,
    problem: Option<Problem>,
}

/// The window's Brandfetch session and the little the page itself remembers.
pub(super) struct Page {
    session: BrandfetchSession,
    /// Replace was chosen, so the key's field shows instead of "Saved".
    replacing: Arc<AtomicBool>,
    outcome: Arc<Mutex<Option<Outcome>>>,
}

impl Page {
    /// Builds the session without I/O. `config` is where `app-settings.json` keeps the switch.
    pub(super) fn new(handle: &Handle, config: &Dirs) -> Self {
        Self {
            session: BrandfetchSession::new(handle.clone(), config.clone()),
            replacing: Arc::default(),
            outcome: Arc::default(),
        }
    }

    fn outcome(&self) -> Option<Outcome> {
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The row's line and tone: what it does, or what it waits for while it's on.
fn line(view: &BrandfetchView) -> (String, &'static str) {
    if !view.loaded || !view.enabled {
        return (ABOUT.into(), "");
    }
    if view.client_id.is_none() || !view.key_set {
        return ("Finish setup".into(), "wait");
    }
    match view.expired.len() {
        0 => (ABOUT.into(), ""),
        1 => ("1 logo needs picking again".into(), "wait"),
        n => (format!("{n} logos need picking again"), "wait"),
    }
}

/// "3 logos; 1 needs a refresh".
fn logos(view: &BrandfetchView) -> String {
    let logos = match view.logos {
        0 => return "No Brandfetch logos yet".into(),
        1 => "1 logo".to_owned(),
        n => format!("{n} logos"),
    };
    match view.need_refresh {
        0 => format!("{logos}, all up to date"),
        1 => format!("{logos}; 1 needs a refresh"),
        n => format!("{logos}; {n} need a refresh"),
    }
}

fn expiry(view: &BrandfetchView) -> String {
    match view.expired.len() {
        0 => "Each logo is fetched again from day 25, so no cached copy is older than 30 days."
            .into(),
        n => format!(
            "{} went 30 days without a refresh, so this PC deleted their cached copy. Their Tiles keep showing them; pick them again to refresh them.",
            if n == 1 {
                "1 logo".to_owned()
            } else {
                format!("{n} logos")
            }
        ),
    }
}

/// What a problem means for the person, worded for the operation that met it.
fn problem_text(problem: Problem, operation: Operation) -> &'static str {
    match problem {
        Problem::InvalidInput if operation == Operation::SaveClientId => {
            "That doesn't look like a client ID. Copy it from the Brandfetch developer portal."
        }
        Problem::InvalidInput if operation == Operation::SaveKey => {
            "That doesn't look like an API key. Copy it from the Brandfetch developer portal."
        }
        Problem::NoKey => "Save an API key first.",
        Problem::KeyRefused => {
            "Brandfetch refused the key. Replace it with the API key from the Brandfetch developer portal."
        }
        Problem::Quota => {
            "Your Brandfetch API requests are used up. Check your plan in the Brandfetch developer portal."
        }
        Problem::Unavailable => {
            "Brandfetch didn't answer. Check the internet connection, then retry."
        }
        Problem::NoKeychain if cfg!(windows) => {
            "Windows Credential Manager isn't available. Restart Open TouchDeck and try again."
        }
        Problem::NoKeychain if cfg!(target_os = "linux") => {
            "No system keychain is available. Start GNOME Keyring or KWallet and try again."
        }
        Problem::NoKeychain => "No system keychain is available. Start it and try again.",
        _ if operation == Operation::Load => {
            "Couldn't read the Brandfetch settings. Restart Open TouchDeck, then retry."
        }
        _ => "Couldn't save the Brandfetch settings. Retry, or restart Open TouchDeck.",
    }
}

/// The part of the page an operation's problem shows under. A key test's shows as its result.
fn place(operation: Operation) -> Option<&'static str> {
    match operation {
        Operation::Load => Some("page"),
        Operation::SetEnabled => Some("switch"),
        Operation::SaveClientId | Operation::ForgetClientId => Some("client-id"),
        Operation::SaveKey | Operation::ForgetKey => Some("key"),
        Operation::TestKey => None,
    }
}

/// The last Test key and its tone.
fn result(test: KeyTestResult) -> (&'static str, &'static str) {
    match test {
        KeyTestResult::NotTested => ("", ""),
        KeyTestResult::Testing => ("Testing the key…", "wait"),
        KeyTestResult::Passed => ("Brandfetch accepted the key.", "ok"),
        KeyTestResult::Failed(problem) => (problem_text(problem, Operation::TestKey), "bad"),
    }
}

impl Screens {
    pub(super) fn wire_brandfetch(self: &Rc<Self>, ui: &AppWindow) {
        let page = ui.global::<Brandfetch>();
        page.set_keychain(KEYCHAIN.into());
        on!(self, page, on_flip, |s, on: bool| {
            s.brandfetch_run(Operation::SetEnabled, move |b| async move {
                b.set_enabled(on).await
            });
        });
        on!(self, page, on_save_client_id, |s, id: SharedString| {
            let id = id.to_string();
            s.brandfetch_run(Operation::SaveClientId, move |b| async move {
                b.save_client_id(id).await
            });
        });
        on!(self, page, on_forget_client_id, |s| {
            s.brandfetch_run(Operation::ForgetClientId, |b| async move {
                b.forget_client_id().await
            });
        });
        on!(self, page, on_save_key, |s, key: SharedString| {
            let key = ApiKey::new(key.to_string());
            s.brandfetch_run(
                Operation::SaveKey,
                move |b| async move { b.save_key(key).await },
            );
        });
        on!(self, page, on_forget_key, |s| {
            s.brandfetch_run(
                Operation::ForgetKey,
                |b| async move { b.forget_key().await },
            );
        });
        on!(self, page, on_test_key, |s| {
            s.brandfetch_run(Operation::TestKey, |b| async move { b.test_key().await });
        });
        on!(self, page, on_replace_key, |s| {
            s.brandfetch.replacing.store(true, Ordering::Release);
            s.refresh();
        });
        on!(self, page, on_keep_key, |s| {
            s.brandfetch.replacing.store(false, Ordering::Release);
            s.refresh();
        });
        let window = ui.as_weak();
        page.on_open_url(move |url| {
            if let Some(ui) = window.upgrade() {
                ui.invoke_open_url(url);
            }
        });
        self.watch("brandfetch".into(), self.brandfetch.session.subscribe());
        // Read now, so the row in the list says whether setup is finished.
        self.load_brandfetch();
    }

    /// Opening the page reads the settings again: another window may have changed them, or
    /// Assets may have changed the logo counts.
    pub(super) fn open_brandfetch(&self) {
        self.brandfetch.replacing.store(false, Ordering::Release);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Brandfetch>()
                .set_confirming_forget(SharedString::new());
        }
        self.load_brandfetch();
    }

    fn load_brandfetch(&self) {
        self.brandfetch_run(Operation::Load, |b| async move { b.load().await });
    }

    /// Starts one operation on the runtime and keeps its result for the page.
    fn brandfetch_run<F, W>(&self, operation: Operation, work: W)
    where
        W: FnOnce(BrandfetchSession) -> F,
        F: Future<Output = Result<(), BrandfetchError>> + Send + 'static,
    {
        let page = &self.brandfetch;
        *page.outcome.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let outcome = page.outcome.clone();
        let replacing = page.replacing.clone();
        let work = work(page.session.clone());
        self.spawn(async move {
            let result = work.await;
            if result.is_ok() && matches!(operation, Operation::SaveKey | Operation::ForgetKey) {
                replacing.store(false, Ordering::Release);
            }
            *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(Outcome {
                operation,
                problem: result.as_ref().err().map(Problem::from),
            });
            wake();
        });
    }

    pub(super) fn refresh_brandfetch(&self, ui: &AppWindow) {
        let view = self.brandfetch.session.view();
        let page = ui.global::<Brandfetch>();
        let (words, tone) = line(&view);
        page.set_line(words.into());
        page.set_tone(tone.into());
        page.set_loaded(view.loaded);
        page.set_enabled(view.enabled);
        page.set_ready(view.client_id.is_some() && view.key_set);
        page.set_busy(view.busy.is_some());
        page.set_testing(view.busy == Some(Operation::TestKey));
        page.set_client_id(view.client_id.as_deref().unwrap_or_default().into());
        page.set_key_set(view.key_set);
        page.set_key_typing(!view.key_set || self.brandfetch.replacing.load(Ordering::Acquire));
        page.set_logos(logos(&view).into());
        page.set_expiry(expiry(&view).into());
        let (words, tone) = result(view.test_result);
        page.set_result(words.into());
        page.set_result_tone(tone.into());
        let notice = self
            .brandfetch
            .outcome()
            .and_then(|o| Some((o.problem?, o.operation, place(o.operation)?)));
        match notice {
            Some((problem, operation, at)) => {
                page.set_notice(problem_text(problem, operation).into());
                page.set_notice_at(at.into());
            }
            None => {
                page.set_notice(SharedString::new());
                page.set_notice_at(SharedString::new());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> BrandfetchView {
        BrandfetchView {
            loaded: true,
            enabled: true,
            client_id: Some("fixture-client".into()),
            key_set: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_row_waits_for_both_keys_only_while_it_is_on() {
        assert_eq!(line(&BrandfetchView::default()), (ABOUT.into(), ""));
        let off = BrandfetchView {
            enabled: false,
            client_id: None,
            ..ready()
        };
        assert_eq!(line(&off), (ABOUT.into(), ""));
        let no_id = BrandfetchView {
            client_id: None,
            ..ready()
        };
        assert_eq!(line(&no_id), ("Finish setup".into(), "wait"));
        let no_key = BrandfetchView {
            key_set: false,
            ..ready()
        };
        assert_eq!(line(&no_key), ("Finish setup".into(), "wait"));
        assert_eq!(line(&ready()), (ABOUT.into(), ""));
        let expired = BrandfetchView {
            expired: vec!["a".into(), "b".into()],
            ..ready()
        };
        assert_eq!(
            line(&expired),
            ("2 logos need picking again".into(), "wait")
        );
    }

    #[test]
    fn counts_say_how_many_need_a_refresh_and_expired() {
        let count = |count, need_refresh| {
            logos(&BrandfetchView {
                logos: count,
                need_refresh,
                ..Default::default()
            })
        };
        assert_eq!(count(0, 0), "No Brandfetch logos yet");
        assert_eq!(count(1, 0), "1 logo, all up to date");
        assert_eq!(count(3, 1), "3 logos; 1 needs a refresh");
        assert_eq!(count(3, 2), "3 logos; 2 need a refresh");
        assert!(expiry(&BrandfetchView::default()).starts_with("Each logo is fetched again"));
        let one = BrandfetchView {
            expired: vec!["a".into()],
            ..Default::default()
        };
        assert!(expiry(&one).starts_with("1 logo went 30 days"));
    }

    #[test]
    fn problems_are_worded_for_their_operation_and_test_results_have_a_tone() {
        assert!(problem_text(Problem::InvalidInput, Operation::SaveClientId).contains("client ID"));
        assert!(problem_text(Problem::InvalidInput, Operation::SaveKey).contains("API key"));
        assert!(problem_text(Problem::Storage, Operation::Load).starts_with("Couldn't read"));
        assert!(problem_text(Problem::Storage, Operation::SetEnabled).starts_with("Couldn't save"));
        assert_eq!(place(Operation::TestKey), None);
        assert_eq!(place(Operation::ForgetKey), Some("key"));
        assert_eq!(result(KeyTestResult::NotTested), ("", ""));
        assert_eq!(result(KeyTestResult::Passed).1, "ok");
        assert_eq!(
            result(KeyTestResult::Failed(Problem::KeyRefused)),
            (problem_text(Problem::KeyRefused, Operation::TestKey), "bad")
        );
    }
}
