use datawicket_link::BRIDGE_NAME;
use datawicket_mcp::T3Code;
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, CONTROL_RADIUS, FIELD_RADIUS, Icon, Logo, Progress,
    StatusRow, code_text,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::{
    CloseGuide, GUIDE_CONTEXT, SelectNext, SelectPrevious,
    guide::{Agents, Guide},
    installing::{Found, Installer, Question, Step},
    recipes::Program,
    t3_code::Request,
};

/// What the dialog and the edge of the window take from the height.
const AROUND: Pixels = px(120.);
/// Two lines for each press of an arrow.
const STEP: Pixels = px(40.);

fn list((found, guide): (&Found, &Guide), cx: &Context<Guide>) -> Div {
    let rows = found.installers.iter();
    let rows = rows.map(|installer| program((installer, guide), cx));
    let request = guide.t3_code.as_ref();
    div()
        .flex()
        .flex_col()
        .child(intro(guide, cx))
        .children(rows)
        .children(request.map(|request| in_t3_code((request, found.t3_code), cx)))
}

fn intro(guide: &Guide, cx: &Context<Guide>) -> Div {
    let words = match guide.is_quitting {
        true => "DataWicket will quit after setup.",
        false => "Each agent asks you for access the first time it needs a database.",
    };
    let programs = guide.not_connected();
    let several = programs.len() > 1;
    let all = Button::new("Connect all")
        .debug_selector(|| "Connect all".to_owned())
        .on_click(cx.listener(move |guide, _, window, cx| {
            guide.look(programs.clone(), (window, cx));
        }));
    div()
        .pb(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(cx.tokens().muted)
                .child(words),
        )
        .children(several.then_some(all))
}

struct Row {
    logo: Logo,
    /// Of all that is said about the agent, the least important.
    hint: Option<SharedString>,
    end: Vec<AnyElement>,
}

fn row((id, row): (String, Row), cx: &Context<Guide>) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .min_h(px(44.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_t_1()
        .border_color(cx.tokens().line)
        .child(Icon::from(row.logo))
        .child(div().font_weight(FontWeight::MEDIUM).child(row.logo.word()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(cx.tokens().muted)
                .children(row.hint),
        )
        .children(row.end)
}

fn program((installer, guide): (&Installer, &Guide), cx: &Context<Guide>) -> Stateful<Div> {
    let program = &installer.program;
    let muted = |words| state((words, cx.tokens().muted));
    let end = match &installer.step {
        Step::Ready => vec![
            copy(("Copy", installer.recipe.clone())).into_any_element(),
            connect((program, guide), cx).into_any_element(),
        ],
        Step::Looking | Step::Installing => vec![muted("Connecting…")],
        Step::Connected => vec![state(("Connected", cx.tokens().green))],
        Step::Installed => vec![state((
            "Connected once you start it again",
            cx.tokens().green,
        ))],
        Step::NotFound => vec![
            muted("Not found"),
            copy(("Copy", installer.recipe.clone())).into_any_element(),
        ],
        // These have the place of the list.
        Step::Failed(_) | Step::NotPutBack { .. } => vec![],
    };
    let shown = Row {
        logo: program.logo(),
        hint: program.folder(),
        end,
    };
    row((program.label(), shown), cx)
}

fn state((words, color): (&'static str, Hsla)) -> AnyElement {
    div()
        .flex_shrink_0()
        .text_color(color)
        .child(words)
        .into_any_element()
}

fn connect((program, guide): (&Program, &Guide), cx: &Context<Guide>) -> Button {
    let (label, program) = (program.label(), program.clone());
    Button::new("Connect")
        .debug_selector(move || format!("Connect {label}"))
        .when(!guide.can_look(), |button| button.opacity(0.5))
        .on_click(cx.listener(move |guide, _, window, cx| {
            guide.look(vec![program.clone()], (window, cx));
        }))
}

fn in_t3_code((request, found): (&Request, T3Code), cx: &Context<Guide>) -> Stateful<Div> {
    let link = request.link.clone();
    let copy = copy(("Copy", request.text.clone())).into_any_element();
    let open = Button::new("Open T3 Code")
        .debug_selector(|| "Open T3 Code".to_owned())
        .on_click(move |_, _, cx| cx.open_url(&link));
    let (hint, end) = match found {
        T3Code::NotFound => (None, vec![state(("Not found", cx.tokens().muted)), copy]),
        T3Code::Found => (
            Some("Send the request that opens there".into()),
            vec![copy, open.into_any_element()],
        ),
        T3Code::Connected => (
            Some("For every agent that you run in it".into()),
            vec![state(("Connected", cx.tokens().green))],
        ),
    };
    let shown = Row {
        logo: Logo::T3Code,
        hint,
        end,
    };
    row((Logo::T3Code.word().to_owned(), shown), cx)
}

fn asks((question, read): (&Question, &ScrollHandle), cx: &Context<Guide>) -> Div {
    let cancel = Button::new("Cancel")
        .debug_selector(|| "Cancel".to_owned())
        .on_click(cx.listener(|guide, _, window, cx| guide.change_nothing((window, cx))));
    let agree = Button::new("Connect")
        .kind(ButtonKind::Primary)
        .debug_selector(|| "Make this change".to_owned())
        .on_click(cx.listener(|guide, _, window, cx| guide.install((window, cx))));
    let all = question.changes.iter();
    let all = all.map(|(program, change)| format!("{}\n{}", program.label(), change.description));
    let all = all.collect::<Vec<_>>().join("\n\n");
    panel(cx)
        .child("This is all that DataWicket does to connect:")
        .child(to_read((all, read), cx))
        .child(buttons([cancel, agree]))
}

fn text_of((installer, read): (&Installer, &ScrollHandle), cx: &Context<Guide>) -> Option<Div> {
    let program = &installer.program;
    match &installer.step {
        Step::Failed(reason) => {
            let reason = to_read((reason.clone(), read), cx);
            Some(failed((installer, reason), cx))
        }
        Step::NotPutBack { words, entry } => {
            let words = to_read((words.clone(), read), cx);
            Some(not_put_back((program, words, entry), cx))
        }
        Step::Ready
        | Step::Looking
        | Step::Installing
        | Step::Connected
        | Step::Installed
        | Step::NotFound => None,
    }
}

fn failed((installer, reason): (&Installer, Div), cx: &Context<Guide>) -> Div {
    let program = &installer.program;
    panel(cx)
        .child(div().text_color(cx.tokens().red).child(format!(
            "{} could not be connected. You can still do it by hand with what Copy gives you.",
            program.label()
        )))
        .child(reason)
        .child(buttons([
            copy(("Copy", installer.recipe.clone())),
            put_away(("Close", program), cx),
        ]))
}

fn not_put_back((program, words, entry): (&Program, Div, &str), cx: &Context<Guide>) -> Div {
    let name = program.label();
    panel(cx)
        .child(div().text_color(cx.tokens().red).child(format!(
            "Connecting failed, and {name} has lost what its settings said before. This is the \
             only copy, so keep it before you close this."
        )))
        .child(words)
        .child(buttons([
            copy(("Copy the old entry", entry.to_owned().into())),
            put_away(("I have it, close", program), cx),
        ]))
}

fn panel(cx: &Context<Guide>) -> Div {
    div()
        .min_h_0()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .rounded(CONTROL_RADIUS)
        .bg(cx.tokens().raised)
}

fn buttons<const COUNT: usize>(all: [Button; COUNT]) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .justify_end()
        .gap(px(8.))
        .children(all)
}

fn put_away((label, program): (&'static str, &Program), cx: &Context<Guide>) -> Button {
    let program = program.clone();
    Button::new(label)
        .debug_selector(|| label.to_owned())
        .on_click(cx.listener(move |guide, _, window, cx| guide.put_away(&program, (window, cx))))
}

fn copy((label, text): (&'static str, SharedString)) -> Button {
    Button::new(label)
        .debug_selector(|| label.to_owned())
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        })
}

/// Gives way when the window has no room for all of it, and says so with a scrollbar.
fn to_read((text, read): (String, &ScrollHandle), cx: &Context<Guide>) -> Div {
    let text = code_box(text.into(), cx)
        .id("to read")
        // Room for the bar.
        .pr(px(18.))
        .overflow_y_scroll()
        .track_scroll(read);
    let bar = Scrollbar::vertical(read)
        .mode(ScrollbarMode::Always)
        .styles(|styles| styles.track(|track| track.bg(transparent_black())));
    div()
        .relative()
        .min_h_0()
        .flex()
        .flex_col()
        .child(text)
        .child(div().absolute().inset_0().child(bar))
}

fn scrolling((all, scrolled): (Div, &ScrollHandle), room: Pixels) -> Div {
    let all = div()
        .id("guide")
        .max_h(room)
        .overflow_y_scroll()
        .track_scroll(scrolled)
        .child(all);
    let bar = Scrollbar::vertical(scrolled);
    div()
        .relative()
        .child(all)
        .child(div().absolute().inset_0().child(bar))
}

fn code_box(text: SharedString, cx: &Context<Guide>) -> Div {
    let tokens = cx.tokens();
    code_text(text)
        .p(px(10.))
        .rounded(FIELD_RADIUS)
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.background)
}

/// One thing at a time: a question, then what went wrong, then the list.
fn content((guide, room): (&Guide, Pixels), cx: &Context<Guide>) -> Div {
    let found = match &guide.agents {
        Agents::Found(found) => found,
        Agents::Looking => {
            return div().child(StatusRow::new(
                "Looking for agents on this Mac…",
                Progress::Waiting,
            ));
        }
        Agents::NoBridge => {
            return div().child(format!(
                "{BRIDGE_NAME} is missing next to this copy of DataWicket, so agents cannot \
                 connect to it. Install DataWicket again."
            ));
        }
        Agents::NotFound(error) => {
            return div()
                .text_color(cx.tokens().red)
                .child(format!("DataWicket could not look for agents: {error}"));
        }
    };
    // Only the text to read gives way.
    let to_read = div().flex().flex_col().max_h(room);
    if let Some(question) = &guide.question {
        return to_read.child(asks((question, &guide.read), cx));
    }
    let mut texts = found.installers.iter();
    match texts.find_map(|it| text_of((it, &guide.read), cx)) {
        Some(first) => to_read.child(first),
        None => list((found, guide), cx),
    }
}

impl Render for Guide {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().height - AROUND;
        scrolling((content((self, room), cx), &self.scrolled), room)
            .track_focus(&self.focus_handle(cx))
            .key_context(GUIDE_CONTEXT)
            .on_action(cx.listener(|guide, _: &CloseGuide, window, cx| guide.close((window, cx))))
            .on_action(cx.listener(|guide, _: &SelectPrevious, _, cx| guide.read_on(-STEP, cx)))
            .on_action(cx.listener(|guide, _: &SelectNext, _, cx| guide.read_on(STEP, cx)))
    }
}
