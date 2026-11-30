//! Background work. Every job carries a token; a result whose token is no
//! longer current (another repository, an older cursor) is dropped, so a late
//! answer never overwrites a newer view.
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use forge_core::features::repositories::Listed;
use forge_core::shared::action::{Outcome, Spec};
use forge_core::shared::cli::CliError;
use forge_core::shared::doc::{Detail, Page, TextLine, WorkView};
use forge_core::shared::identity::HostRef;

#[derive(Debug)]
pub enum Kind {
    /// One repository source (host) of the current scope.
    Repos {
        source: usize,
    },
    Work {
        view: WorkView,
        append: bool,
    },
    Preview {
        key: String,
    },
    /// Enter on a row (`key`); `section` opens that section once it arrives.
    Open {
        key: String,
        section: Option<&'static str>,
    },
    /// Refresh of the top detail frame (live job, `r` in the detail).
    Reload {
        key: String,
    },
    Account(HostRef),
    /// Builds an action's form from fresh provider data.
    Prepare {
        name: &'static str,
    },
    /// The Review page of the open form.
    Review,
    /// An executed write; `id` is its Activity entry.
    Op {
        id: u64,
    },
}

pub enum Output {
    Repos(Result<(Vec<Listed>, bool), CliError>),
    Page(Result<Page, CliError>),
    Detail(Result<Detail, CliError>),
    Account(Result<String, CliError>),
    Spec(Result<Spec, CliError>),
    Review(Result<Vec<TextLine>, String>),
    Op(Result<Outcome, CliError>),
}

pub struct Done {
    pub token: u64,
    pub kind: Kind,
    pub output: Output,
}

pub struct Jobs {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    next: u64,
    running: usize,
}

impl Jobs {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            next: 0,
            running: 0,
        }
    }

    pub fn token(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub fn running(&self) -> usize {
        self.running
    }

    pub fn spawn(
        &mut self,
        token: u64,
        kind: Kind,
        work: impl FnOnce() -> Output + Send + 'static,
    ) {
        let tx = self.tx.clone();
        self.running += 1;
        thread::spawn(move || {
            let output = work();
            let _ = tx.send(Done {
                token,
                kind,
                output,
            });
        });
    }

    pub fn try_recv(&mut self) -> Option<Done> {
        let done = self.rx.try_recv().ok()?;
        self.running = self.running.saturating_sub(1);
        Some(done)
    }
}
