use super::*;
use gpui_component::tooltip::Tooltip;
use sidebar::Status;

#[derive(Default)]
pub(super) struct Tracks {
    pub background: Vec<Value>,
    pub subagents: Vec<Value>,
}

pub(super) enum Panel {
    Background,
    Subagents,
    Detail(String, Option<String>),
}

fn status(agent: &Value) -> Status {
    let work = &agent["backgroundWork"];
    match Status::of(agent) {
        Status::Failed => Status::Failed,
        Status::Waiting => Status::Waiting,
        Status::Running => Status::Running,
        _ if work["runningCount"]
            .as_u64()
            .or_else(|| work["count"].as_u64())
            .unwrap_or(0)
            > 0 =>
        {
            Status::Running
        }
        // A finished child stays on the track, regardless of unread state.
        _ => Status::Idle,
    }
}

fn label(agent: &Value) -> &str {
    ["description", "title", "id"]
        .into_iter()
        .map(|key| string(agent, key).trim())
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("new agent"))
        .unwrap_or_default()
}

fn pill(id: &'static str, selected: bool) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .h(px(26.))
        .px(px(10.))
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(rgb(if selected { BUBBLE } else { BORDER }))
        .bg(rgb(if selected { SELECTED } else { PANEL }))
        .text_color(rgb(if selected { FG } else { SOFT }))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SELECTED)).text_color(rgb(FG)))
}

fn facts(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(SOFT))
        .child(text.into())
}

impl Workspace {
    pub(super) fn composer_tracks(
        &self,
        id: &str,
        tracks: &Tracks,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let parent = self.agents.get(id);
        let count = if tracks.background.is_empty() {
            parent
                .and_then(|a| a["backgroundWork"]["count"].as_u64())
                .unwrap_or(0) as usize
        } else {
            tracks.background.len()
        };
        let native = self
            .children
            .get(id)
            .into_iter()
            .flatten()
            .map(|&ix| &self.agents[&self.order[ix]]);
        let children = native.chain(
            tracks
                .subagents
                .iter()
                .filter(|a| a["parentSubagentId"].is_null()),
        );
        let mut total = 0;
        let (mut waiting, mut failed, mut working) = (0, 0, 0);
        for child in children.clone() {
            total += 1;
            match status(child) {
                Status::Waiting => waiting += 1,
                Status::Failed => failed += 1,
                Status::Running => working += 1,
                _ => (),
            }
        }
        if count == 0 && total == 0 {
            return None;
        }
        let panel = self.track_panel.as_ref().filter(|panel| {
            self.nav.active() == Some(id)
                && match panel {
                    Panel::Background => count > 0,
                    _ => total > 0,
                }
        });
        let mut bar = h_flex()
            .w_full()
            .max_w(px(820.))
            .relative()
            .flex_wrap()
            .gap(px(6.));
        if count > 0 {
            let selected = matches!(panel, Some(Panel::Background));
            bar = bar.child(
                pill("background-work", selected)
                    .child(Status::Running.mark())
                    .child(format!(
                        "{count} background task{}",
                        if count == 1 { "" } else { "s" }
                    ))
                    .on_click(cx.listener(move |s, _, _, c| {
                        s.track_panel = (!selected).then_some(Panel::Background);
                        c.notify();
                    })),
            );
        }
        if total > 0 {
            let selected = matches!(panel, Some(Panel::Subagents | Panel::Detail(..)));
            let title = format!("{total} subagent{}", if total == 1 { "" } else { "s" });
            let mut trigger = pill("subagents", selected);
            for (n, state, name) in [
                (
                    waiting,
                    Status::Waiting,
                    if waiting == 1 {
                        "needs input"
                    } else {
                        "need input"
                    },
                ),
                (failed, Status::Failed, "failed"),
                (working, Status::Running, "working"),
            ] {
                if n > 0 {
                    trigger = trigger.child(state.mark()).child(format!("{n} {name}"));
                }
            }
            if waiting + failed + working == 0 {
                trigger = trigger.child(title.clone());
            }
            bar = bar.child(
                trigger
                    .tooltip(move |w, c| Tooltip::new(title.clone()).build(w, c))
                    .on_click(cx.listener(move |s, _, _, c| {
                        s.track_panel = (!selected).then_some(Panel::Subagents);
                        c.notify();
                    })),
            );
        }
        if let Some(panel) = panel {
            let detail = match panel {
                Panel::Detail(child, text) => tracks
                    .subagents
                    .iter()
                    .find(|a| a["id"] == child.as_str())
                    .map(|agent| (agent, child, text)),
                _ => None,
            };
            let mut list = v_flex()
                .id(match panel {
                    Panel::Background => "background-list",
                    Panel::Subagents => "subagent-list",
                    Panel::Detail(..) => "subagent-detail",
                })
                .absolute()
                .bottom(relative(1.))
                .left_0()
                .mb(px(8.))
                .w_full()
                .max_w(px(520.))
                .max_h(px(320.))
                .overflow_y_scroll()
                .occlude()
                .p(px(6.))
                .gap(px(2.))
                .shadow_md()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .text_size(px(13.))
                .text_color(rgb(FG))
                .on_mouse_down_out(cx.listener(|s, _, _, c| {
                    s.track_panel = None;
                    c.notify();
                }));
            match (panel, detail) {
                (Panel::Background, _) => {
                    if tracks.background.is_empty() {
                        list = list.child(facts("Waiting for background work details…").p_2());
                    }
                    for item in &tracks.background {
                        let command = string(item, "command");
                        let title = item["description"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                if command.is_empty() {
                                    string(item, "id")
                                } else {
                                    command
                                }
                            });
                        list = list.child(
                            v_flex()
                                .flex_none()
                                .p_2()
                                .gap_1()
                                .child(title.to_owned())
                                .when(!command.is_empty() && command != title, |el| {
                                    el.child(facts(command.to_owned()).font_family(mono()))
                                })
                                .child(facts(format!(
                                    "{} · {} · running",
                                    string(item, "kind"),
                                    string(item, "id")
                                ))),
                        );
                    }
                }
                (_, Some((agent, child, text))) => {
                    list = list.child(
                        h_flex()
                            .id("back-to-children")
                            .gap_2()
                            .p_2()
                            .flex_none()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SELECTED)))
                            .child(icon("chevron-left", 14.))
                            .child("Subagents")
                            .on_click(cx.listener(|s, _, _, c| {
                                s.track_panel = Some(Panel::Subagents);
                                c.notify();
                            })),
                    );
                    list = list.child(
                        v_flex()
                            .flex_none()
                            .p_2()
                            .gap_2()
                            .child(label(agent).to_owned())
                            .child(facts(format!(
                                "{} · {} · {}",
                                child,
                                string(agent, "provider"),
                                string(agent, "status")
                            )))
                            .child(facts("Recent activity"))
                            .child(match text.as_deref() {
                                None => "Loading…".to_owned(),
                                Some("") => "No activity yet".to_owned(),
                                Some(text) => text.to_owned(),
                            }),
                    );
                    for nested in tracks
                        .subagents
                        .iter()
                        .filter(|a| a["parentSubagentId"] == child.as_str())
                    {
                        list = list.child(self.subagent_row(id, nested, cx));
                    }
                }
                _ => {
                    let mut rows: Vec<_> = children.collect();
                    let priority = |a: &Value| match status(a) {
                        Status::Waiting => 0,
                        Status::Running => 1,
                        Status::Failed => 2,
                        _ => 3,
                    };
                    rows.sort_by(|a, b| {
                        priority(a)
                            .cmp(&priority(b))
                            .then_with(|| string(b, "createdAt").cmp(string(a, "createdAt")))
                    });
                    for agent in rows {
                        list = list.child(self.subagent_row(id, agent, cx));
                    }
                }
            }
            bar = bar.child(list);
        }
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .justify_center()
                .px(px(16.))
                .pb(px(8.))
                .text_size(px(12.))
                .line_height(px(18.))
                .child(bar),
        )
    }

    fn subagent_row(&self, parent: &str, agent: &Value, cx: &Context<Self>) -> Stateful<Div> {
        let id = string(agent, "id").to_owned();
        let native = agent["type"] == "agent";
        let title = label(agent);
        let state = status(agent);
        let status_label = match state {
            Status::Running => "Working",
            Status::Failed => "Failed",
            Status::Waiting => "Needs input",
            _ if agent["status"] == "canceled" => "Canceled",
            _ if agent["status"] == "completed" => "Finished",
            _ => "Idle",
        };
        let subtitle = ["subtitle", "title", "model", "provider"]
            .into_iter()
            .map(|key| string(agent, key))
            .find(|s| !s.is_empty() && *s != title)
            .unwrap_or_default();
        let parent = parent.to_owned();
        h_flex()
            .id(SharedString::from(format!("child-{native}-{id}")))
            .flex_none()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_2()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SELECTED)))
            .child(icon(provider_icon(string(agent, "provider")), 16.))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child(title.to_owned()))
                    .when(!subtitle.is_empty(), |el| {
                        el.child(facts(subtitle.to_owned()).truncate())
                    }),
            )
            .child(state.mark())
            .child(facts(status_label).flex_none())
            .child(icon("chevron-right", 13.))
            .on_click(cx.listener(move |s, _, w, c| {
                if native {
                    s.open(&id, false, w, c);
                } else {
                    s.track_panel = Some(Panel::Detail(id.clone(), None));
                    s.sender
                        .send(json!({"type":"subagent.inspect", "id":parent, "subagentId":id}));
                    c.notify();
                }
            }))
    }
}
