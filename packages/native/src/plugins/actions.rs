// Board writes in flight, one per card. A write whose answer was lost is never
// sent again by the desktop: it waits for the board after reconnecting and is
// either recognised as applied or handed back to the user to decide.
use super::{list, text};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Sending,
    // The request may have reached verify; the board has not been checked yet.
    Unknown,
    // A fresh board shows no sign of it. The user may send it again by hand.
    Unconfirmed,
}

pub(super) struct Action {
    pub token: u64,
    pub method: &'static str,
    op: String,
    pub repo: Option<String>,
    pub card: String,
    pub state: Outcome,
    // The start of the text it sent (feedback note, new slice prompt), whitespace-collapsed.
    expect: String,
    // Card ids on the board when it was sent; a new slice must be a new one.
    before: Vec<String>,
}

impl Action {
    pub fn op(&self) -> &str {
        &self.op
    }

    pub fn label(&self) -> &'static str {
        match self.op() {
            "approve" => "Approve",
            "feedback" => "Feedback",
            "pick-answer" => "Answer",
            "chat" => "Message",
            "resume-slice" => "Resume",
            "spawn" => "New slice",
            "spawn-done" => "Mark done",
            "hub-restart" => "Orchestrator restart",
            "peek" => "Peek",
            "unreleased" => "Commit refresh",
            "notes.write" => "Notes save",
            "notes.read" => "Notes",
            "stats.refresh" => "Sample refresh",
            _ => "Request",
        }
    }

    // Only these change verify state in a way a second send would duplicate.
    fn repeats_harm(&self) -> bool {
        matches!(
            self.op(),
            "approve"
                | "feedback"
                | "pick-answer"
                | "chat"
                | "resume-slice"
                | "spawn"
                | "spawn-done"
                | "hub-restart"
        )
    }

    pub fn busy(&self) -> bool {
        self.state != Outcome::Unconfirmed
    }

    pub fn notice(&self) -> String {
        let label = self.label();
        match self.state {
            Outcome::Sending => format!("{label} sending…"),
            Outcome::Unknown => format!(
                "{label}: connection lost before verify answered. Checking the board after reconnecting; it will not be sent again."
            ),
            Outcome::Unconfirmed => format!(
                "{label} not confirmed: the board shows no sign of it. Check the card, then send it again if needed."
            ),
        }
    }
}

pub(super) enum Settled {
    Done(Action),
    Failed(Action, String),
    // Kept as `Outcome::Unknown` until a board is reconciled.
    Unknown,
}

#[derive(Default)]
pub(super) struct Actions {
    list: Vec<Action>,
    offline: bool,
}

// Card key for a request: the slice or spawn id, the pane a message goes to,
// "spawn" for a new slice, and "" for project-wide requests.
pub(super) fn card_of(method: &str, input: &Value) -> String {
    let action = &input["action"];
    if method != "board.act" {
        return String::new();
    }
    match text(&action["op"]) {
        "spawn" => "spawn".into(),
        "chat" => format!("pane:{}", text(&action["pane"])),
        _ => text(&action["id"]).to_owned(),
    }
}

fn slices(board: &Value) -> impl Iterator<Item = &Value> {
    list(&board["groups"])
        .iter()
        .flat_map(|group| list(&group["slices"]))
}

fn cards(board: &Value) -> impl Iterator<Item = &Value> {
    slices(board).chain(list(&board["spawns"]))
}

// verify's states for an approved card: its status, then the lander's.
const APPROVED: [&str; 7] = [
    "approved",
    "pending",
    "queued",
    "landing",
    "landed",
    "needs-agent",
    "handed",
];
const EXPECT_CHARS: usize = 60;

fn normalized(value: &str) -> String {
    let mut out = String::new();
    for word in value.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.chars().take(EXPECT_CHARS).collect()
}

// Whether the board shows this specific request as done. Any other change on
// the card (a new ask, a block, an agent's own restart) is not evidence.
fn evidence(board: &Value, action: &Action) -> bool {
    if board.is_null() || board["missing"].as_bool() == Some(true) {
        return false;
    }
    let card = slices(board).find(|s| s["id"] == action.card.as_str());
    match action.op() {
        "approve" => card.is_some_and(|s| {
            let status = text(&s["status"]);
            s["merged"].as_bool() == Some(true) || APPROVED.iter().any(|a| *a == status)
        }),
        // Back to working with this note recorded as its feedback.
        "feedback" => card.is_some_and(|s| {
            s["status"] == "working"
                && !action.expect.is_empty()
                && normalized(text(&s["sentBack"])).starts_with(&action.expect)
        }),
        // The question this answered is gone; the card itself is still there.
        "pick-answer" => card.is_some_and(|s| s["pick"].is_null()),
        "spawn-done" => {
            action.before.iter().any(|id| *id == action.card)
                && !list(&board["spawns"])
                    .iter()
                    .any(|s| s["id"] == action.card.as_str())
        }
        // A card that wasn't there before, titled with the start of this prompt.
        "spawn" => cards(board).any(|s| {
            let title = normalized(text(&s["title"]));
            !title.is_empty()
                && !action.expect.is_empty()
                && !action.before.iter().any(|id| s["id"] == id.as_str())
                && (action.expect.starts_with(&title) || title.starts_with(&action.expect))
        }),
        // Messages and restarts leave no trace that only they could have made.
        _ => false,
    }
}

impl Actions {
    pub fn card(&self, repo: Option<&str>, card: &str) -> Option<&Action> {
        self.list
            .iter()
            .find(|a| a.repo.as_deref() == repo && a.card == card)
    }

    pub fn token(&self, token: u64) -> Option<&Action> {
        self.list.iter().find(|a| a.token == token)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Action> {
        self.list.iter()
    }

    pub fn busy(&self) -> bool {
        self.list.iter().any(Action::busy)
    }

    // Refuses a second request on a card until the first settles. A new send
    // replaces an unconfirmed one: the user chose to repeat it.
    pub fn begin(
        &mut self,
        token: u64,
        method: &'static str,
        input: &Value,
        repo: Option<String>,
        board: &Value,
    ) -> bool {
        let card = card_of(method, input);
        if let Some(i) = self
            .list
            .iter()
            .position(|a| a.repo == repo && a.card == card)
        {
            if self.list[i].busy() {
                return false;
            }
            self.list.remove(i);
        }
        let op = match method {
            "board.act" => text(&input["action"]["op"]),
            method => method,
        };
        let action = &input["action"];
        let expect = normalized(match op {
            "feedback" => text(&action["note"]),
            "spawn" => text(&action["text"]),
            _ => "",
        });
        let before = match op {
            "spawn" | "spawn-done" => cards(board).map(|s| text(&s["id"]).to_owned()).collect(),
            _ => Vec::new(),
        };
        self.list.push(Action {
            token,
            method,
            op: op.to_owned(),
            repo,
            card,
            state: Outcome::Sending,
            expect,
            before,
        });
        true
    }

    pub fn settle(&mut self, token: u64, event: &Value) -> Option<Settled> {
        let i = self.list.iter().position(|a| a.token == token)?;
        let Some(error) = event["error"].as_str() else {
            return Some(Settled::Done(self.list.remove(i)));
        };
        if event["uncertain"].as_bool() == Some(true) && self.list[i].repeats_harm() {
            self.list[i].state = Outcome::Unknown;
            return Some(Settled::Unknown);
        }
        Some(Settled::Failed(self.list.remove(i), error.to_owned()))
    }

    // Writes in flight may already have run; reads and idempotent writes can
    // simply be asked again, so they are dropped.
    pub fn disconnect(&mut self) {
        self.offline = true;
        self.list.retain(|a| a.repeats_harm());
        for action in &mut self.list {
            if action.state == Outcome::Sending {
                action.state = Outcome::Unknown;
            }
        }
    }

    pub fn reconnect(&mut self) {
        self.offline = false;
    }

    pub fn dismiss(&mut self, token: u64) {
        self.list
            .retain(|a| a.token != token || a.state != Outcome::Unconfirmed);
    }

    pub fn drop_method(&mut self, method: &str) {
        self.list.retain(|a| a.method != method);
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }

    // Checks a fresh board for evidence of each uncertain request. Returns the
    // requests it shows as applied (removed) and those now unconfirmed.
    pub fn reconcile(&mut self, repo: &str, board: &Value) -> (Vec<Action>, Vec<u64>) {
        let mut applied = Vec::new();
        let mut unconfirmed = Vec::new();
        if self.offline {
            return (applied, unconfirmed);
        }
        let mut i = 0;
        while i < self.list.len() {
            let action = &mut self.list[i];
            if action.state == Outcome::Sending || action.repo.as_deref() != Some(repo) {
                i += 1;
                continue;
            }
            if evidence(board, action) {
                applied.push(self.list.remove(i));
                continue;
            }
            if action.state == Outcome::Unknown {
                action.state = Outcome::Unconfirmed;
                unconfirmed.push(action.token);
            }
            i += 1;
        }
        (applied, unconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn board(status: &str) -> Value {
        json!({"focus":"game", "groups":[{"id":"ready","slices":[
            {"id":"fix-hud","status":status,"ask":"","reason":"","pick":null,"merged":false}
        ]}], "spawns":[], "hub":{"pane":"p1","agent":"a1"}})
    }

    fn approve(actions: &mut Actions, token: u64, board: &Value) -> bool {
        actions.begin(
            token,
            "board.act",
            &json!({"repo":"game","action":{"op":"approve","id":"fix-hud"}}),
            Some("game".into()),
            board,
        )
    }

    #[test]
    fn cards_track_their_own_requests() {
        let mut actions = Actions::default();
        let ready = board("ready");
        assert!(approve(&mut actions, 1, &ready));
        assert!(!approve(&mut actions, 2, &ready), "a second approve waits");
        assert!(actions.begin(
            3,
            "board.act",
            &json!({"repo":"game","action":{"op":"feedback","id":"other"}}),
            Some("game".into()),
            &ready,
        ));
        assert!(
            actions.begin(
                4,
                "notes.read",
                &json!({"repo":"game"}),
                Some("game".into()),
                &ready
            ),
            "project requests don't wait for cards"
        );
        assert_eq!(actions.card(Some("game"), "fix-hud").unwrap().token, 1);
        assert!(actions.card(Some("other-game"), "fix-hud").is_none());
    }

    #[test]
    fn lost_approval_is_applied_once_the_board_moves() {
        let mut actions = Actions::default();
        approve(&mut actions, 1, &board("ready"));
        actions.disconnect();
        assert_eq!(actions.token(1).unwrap().state, Outcome::Unknown);
        let (applied, _) = actions.reconcile("game", &board("approved"));
        assert!(applied.is_empty(), "no reconciliation while offline");
        actions.reconnect();
        let (applied, unconfirmed) = actions.reconcile("game", &board("landing"));
        assert_eq!(applied.len(), 1);
        assert!(unconfirmed.is_empty());
        assert!(actions.token(1).is_none());
    }

    #[test]
    fn lost_approval_on_an_unchanged_card_is_handed_back_not_resent() {
        let mut actions = Actions::default();
        approve(&mut actions, 1, &board("ready"));
        let lost = json!({"error":"Connection lost", "uncertain":true});
        assert!(matches!(actions.settle(1, &lost), Some(Settled::Unknown)));
        assert!(
            !approve(&mut actions, 2, &board("ready")),
            "blocked while unknown"
        );
        let (applied, unconfirmed) = actions.reconcile("game", &board("ready"));
        assert!(applied.is_empty());
        assert_eq!(unconfirmed, vec![1]);
        assert!(!actions.busy());
        // Only the user repeats it, and the retry replaces the old entry.
        assert!(approve(&mut actions, 3, &board("ready")));
        assert_eq!(actions.iter().count(), 1);
    }

    #[test]
    fn unrelated_card_changes_are_not_evidence_of_an_approval() {
        let mut actions = Actions::default();
        approve(&mut actions, 1, &board("ready"));
        actions.settle(1, &json!({"error":"lost", "uncertain":true}));
        let mut asked = board("ready");
        asked["groups"][0]["slices"][0]["ask"] = json!("Which map?");
        for changed in [board("blocked"), board("working"), board("failed"), asked] {
            let (applied, _) = actions.reconcile("game", &changed);
            assert!(applied.is_empty(), "{changed}");
        }
        assert_eq!(actions.token(1).unwrap().state, Outcome::Unconfirmed);
    }

    fn feedback(actions: &mut Actions, note: &str) {
        actions.begin(
            1,
            "board.act",
            &json!({"action":{"op":"feedback","id":"fix-hud","note":note}}),
            Some("game".into()),
            &board("ready"),
        );
        actions.settle(1, &json!({"error":"lost", "uncertain":true}));
    }

    fn sent_back(note: &str) -> Value {
        let mut b = board("working");
        b["groups"][0]["slices"][0]["sentBack"] = json!(note);
        b
    }

    #[test]
    fn feedback_needs_its_own_note_on_the_card() {
        let mut actions = Actions::default();
        feedback(&mut actions, "The   score label\noverlaps the minimap");
        // Back to working for another reason, or with someone else's note.
        let (applied, _) = actions.reconcile("game", &board("working"));
        assert!(applied.is_empty());
        let (applied, _) = actions.reconcile("game", &sent_back("Make the button red"));
        assert!(applied.is_empty());
        assert_eq!(actions.token(1).unwrap().state, Outcome::Unconfirmed);
        let (applied, _) =
            actions.reconcile("game", &sent_back("The score label overlaps the minimap"));
        assert_eq!(applied.len(), 1);
    }

    #[test]
    fn unconfirmed_request_clears_when_the_card_changes_later() {
        let mut actions = Actions::default();
        approve(&mut actions, 1, &board("ready"));
        actions.settle(1, &json!({"error":"timeout", "uncertain":true}));
        actions.reconcile("game", &board("ready"));
        let (applied, _) = actions.reconcile("game", &board("approved"));
        assert_eq!(applied.len(), 1);
    }

    #[test]
    fn reads_fail_plainly_and_are_dropped_on_disconnect() {
        let mut actions = Actions::default();
        let ready = board("ready");
        actions.begin(1, "notes.read", &json!({}), Some("game".into()), &ready);
        let lost = json!({"error":"Connection lost", "uncertain":true});
        assert!(matches!(
            actions.settle(1, &lost),
            Some(Settled::Failed(_, _))
        ));
        actions.begin(2, "notes.write", &json!({}), Some("game".into()), &ready);
        approve(&mut actions, 3, &ready);
        actions.disconnect();
        assert!(actions.token(2).is_none());
        assert_eq!(actions.token(3).unwrap().state, Outcome::Unknown);
    }

    #[test]
    fn messages_and_missing_boards_are_never_assumed_applied() {
        let mut actions = Actions::default();
        let ready = board("ready");
        actions.begin(
            1,
            "board.act",
            &json!({"action":{"op":"chat","pane":"p9","text":"hi"}}),
            Some("game".into()),
            &ready,
        );
        assert_eq!(actions.token(1).unwrap().card, "pane:p9");
        approve(&mut actions, 2, &ready);
        actions.disconnect();
        actions.reconnect();
        let (applied, unconfirmed) = actions.reconcile("game", &json!({"missing":true}));
        assert!(applied.is_empty());
        assert_eq!(unconfirmed, vec![1, 2]);
    }

    #[test]
    fn new_slice_needs_a_new_card_titled_with_its_prompt() {
        let mut actions = Actions::default();
        let mut before = board("ready");
        before["groups"][0]["slices"][0]["title"] = json!("Fix the HUD overlap");
        actions.begin(
            1,
            "board.act",
            &json!({"action":{"op":"spawn","text":"Fix the HUD overlap on phones"}}),
            Some("game".into()),
            &before,
        );
        actions.settle(1, &json!({"error":"lost", "uncertain":true}));
        // The existing card with a matching title, and an unrelated new spawn, don't count.
        let mut other = before.clone();
        other["spawns"] = json!([{"id":"tidy-assets","title":"Tidy unused assets"}]);
        let (applied, _) = actions.reconcile("game", &other);
        assert!(applied.is_empty());
        let mut after = before.clone();
        after["spawns"] = json!([{"id":"hud-phones","title":"Fix the HUD overlap on phones"}]);
        let (applied, _) = actions.reconcile("game", &after);
        assert_eq!(applied.len(), 1);
    }
}
