mod address;
mod boxes;
mod choices;
mod draft;
mod editing;
mod fields;
mod routing;
mod running;
mod steps;
#[cfg(test)]
mod tests;
mod trouble;
mod view;

use std::sync::Arc;

use datawicket_aws::{AwsProfile, ProfileFault};
use datawicket_core::connection::{Connection, ConnectionId, FolderId, SignInKind};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, KeyBinding, ScrollHandle, SharedString,
    Subscription, Window,
};
use gpui_component::input::InputState;

use self::{
    address::{Spec, Unreadable},
    boxes::Boxes,
    choices::{Gap, PasswordBox},
    draft::{Draft, Origin},
    running::{Test, Work},
    trouble::Trouble,
};
use crate::{
    actions::Save,
    services::Services,
    sidebar::{LAST, has_same_destination},
};

const CONTEXT: &str = "ConnectionForm";

/// What the form is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    /// Starts in this folder.
    New(Option<FolderId>),
    Saved(ConnectionId),
}

/// The form is done, and this is the connection to open.
pub struct Saved(pub ConnectionId);

pub struct ConnectionForm {
    subject: Subject,
    draft: Draft,
    /// As it was when the form opened.
    original: Connection,
    boxes: Boxes,
    url: UrlBox,
    profiles: Result<Vec<AwsProfile>, ProfileFault>,
    profile_focus: FocusHandle,
    /// Stays with the button that tests while its label changes.
    test_focus: FocusHandle,
    gap: Option<Gap>,
    test: Option<Test>,
    trouble: Option<Trouble>,
    work: Option<Work>,
    is_saving: bool,
    /// No password is saved, though the connection signs in with one. Holds what to open once it is:
    /// this connection, or the writer that reads from it.
    lacks_password_for: Option<ConnectionId>,
    scroll: ScrollHandle,
    services: Services,
    _events: Vec<Subscription>,
}

/// What was made of the text in the URL box.
#[derive(Default)]
struct UrlBox {
    /// The text the rest is about.
    read: SharedString,
    spec: Option<Spec>,
    fault: Option<Unreadable>,
    is_pasted: bool,
}

pub fn shortcuts() -> Vec<KeyBinding> {
    // A text field has its own use for these keys.
    ["ConnectionForm", "ConnectionForm > Input"]
        .map(|context| KeyBinding::new("cmd-enter", Save, Some(context)))
        .into()
}

impl EventEmitter<Saved> for ConnectionForm {}

impl ConnectionForm {
    pub fn new(
        (subject, draft, services): (Subject, Draft, Services),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let boxes = Boxes::new(&draft.texts, window, cx);
        let mut events = boxes.follow(window, cx);
        events.push(cx.on_release_in(window, |form, window, cx| {
            form.boxes.forget_secrets((window, cx));
        }));
        let form = Self {
            subject,
            original: draft.connection(),
            _events: events,
            boxes,
            draft,
            url: UrlBox::default(),
            profiles: Ok(vec![]),
            profile_focus: cx.focus_handle().tab_stop(true),
            test_focus: cx.focus_handle().tab_stop(true),
            gap: None,
            test: None,
            trouble: None,
            work: None,
            is_saving: false,
            lacks_password_for: None,
            scroll: ScrollHandle::new(),
            services,
        };
        form.show_hints(window, cx);
        form.load_profiles(cx);
        form
    }

    pub fn subject(&self) -> Subject {
        self.subject
    }

    /// `opened` could not be opened, because no password is saved for the connection of this form.
    pub fn ask_password(
        &mut self,
        opened: ConnectionId,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.lacks_password_for = Some(opened);
        self.gap = self.draft.gap(PasswordBox::Empty);
        self.show_hints(window, cx);
        cx.notify();
    }

    fn load_profiles(&self, cx: &Context<Self>) {
        let aws = self.services.aws.clone();
        let loading = self.services.bridge.run(async move { aws.list().await });
        cx.spawn(async move |form, cx| {
            let profiles = loading.await.unwrap_or(Err(ProfileFault::Files));
            // The tab was closed.
            form.update(cx, |form, cx| {
                form.profiles = profiles;
                cx.notify();
            })
            .unwrap_or(());
        })
        .detach();
    }

    fn is_changed(&self, cx: &App) -> bool {
        let is_typed = |input: &Entity<InputState>| !input.read(cx).value().is_empty();
        self.draft.connection() != self.original
            || self.draft.missing_reader().is_some()
            || is_typed(&self.boxes.url)
            || is_typed(&self.boxes.password)
    }

    /// The field is not there for another way to sign in, which can be picked meanwhile.
    fn asks_password(&self) -> bool {
        self.lacks_password_for.is_some()
            && self.draft.connection().sign_in.kind() == SignInKind::Password
    }

    /// Editing a connection does not ask for its password again, unless it now leads elsewhere.
    fn has_saved_password(&self) -> bool {
        match self.subject {
            Subject::New(_) => false,
            Subject::Saved(_) => {
                self.lacks_password_for.is_none()
                    && self.original.sign_in.kind() == SignInKind::Password
                    && has_same_destination(&self.original, &self.draft.connection())
            }
        }
    }
}

/// `None` when the connection is gone.
pub fn first_draft(subject: Subject, services: &Services, cx: &App) -> Option<Draft> {
    let home = services.home.clone();
    match subject {
        Subject::New(folder) => {
            let origin = Origin {
                id: ConnectionId::generate(),
                position: LAST,
                saved: None,
                home,
            };
            let engine = services.engines.engines().first()?;
            Some(Draft::new((origin, folder), Arc::clone(engine)))
        }
        Subject::Saved(id) => {
            let known = services.known.read(cx).find(id)?;
            Some(Draft::of((&known.saved, Arc::clone(&known.engine)), home))
        }
    }
}
