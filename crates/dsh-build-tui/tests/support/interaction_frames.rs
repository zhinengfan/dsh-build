//! Exercise real key routing and inspect the cells a terminal would receive.
use super::*;
use dsh_build_tui::dto::TuiAction;
use ratatui::style::Modifier;
use serde_json::Value;

struct Chat {
    model: TimelineModel,
    shared: SharedState,
    input: TextArea,
}

impl Chat {
    fn new() -> Self {
        set_locale(Locale::Zh);
        let mut chat = Self {
            model: TimelineModel::new(),
            shared: SharedState::new(),
            input: TextArea::new(),
        };
        chat.model
            .apply(&control("screen_mode", json!({"mode":"fullscreen"})));
        chat.bind("work", "a", 1);
        chat
    }

    fn bind(&mut self, session: &str, instance: &str, generation: u32) {
        self.model.apply(&control("session_reset", json!({
            "sessionId":session, "instance":instance, "generation":generation, "sessionSwitch":true
        })));
    }

    fn event(&mut self, kind: &str, mut payload: Value) {
        payload["instance"] = json!("a");
        self.model
            .apply(&control(kind, payload).with_session_address("work"));
    }

    fn durable(&mut self, seq: u32, kind: &str, payload: Value) {
        self.model
            .apply(&PresentationEvent::new(seq, kind, payload).with_session_address("work"));
    }

    fn press(&mut self, code: KeyCode) {
        handle_key(&key(code), &self.shared, &mut self.input, &mut self.model);
        let mut release = key(code);
        release.kind = crossterm::event::KeyEventKind::Release;
        handle_key(&release, &self.shared, &mut self.input, &mut self.model);
    }

    fn ctrl(&mut self, ch: char) {
        handle_key(
            &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            &self.shared,
            &mut self.input,
            &mut self.model,
        );
    }

    fn none(&self) {
        assert!(
            self.shared.sink.lock().unwrap().drain().is_empty(),
            "no decision should have left the card"
        );
    }

    fn action(&self) -> TuiAction {
        let mut actions = self.shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        actions.pop().unwrap()
    }

    fn frame(&mut self, name: &str, needs: &[&str]) {
        for width in [80, 44] {
            let frame = render(&mut self.model, width, 24);
            let text = frame.frame_text();
            for needle in needs {
                assert!(text.contains(needle), "{name} missing {needle}: {text}");
            }
            for y in 0..24 {
                assert_eq!(
                    frame.row_text(y).width(),
                    usize::from(width),
                    "{name} row {y}"
                );
                for cell in frame.glyph_cells(y) {
                    if cell.symbol() == "▎" {
                        assert!(
                            !cell.modifier.intersects(Modifier::REVERSED | Modifier::DIM),
                            "{name}: {cell:?}"
                        );
                    }
                    if std::env::var_os("NO_COLOR").is_some() {
                        assert!(
                            !cell.modifier.contains(Modifier::DIM),
                            "{name} row {y}: {cell:?}"
                        );
                    }
                }
            }
        }
    }

    fn tool(&mut self, n: usize) {
        self.durable(
            n as u32,
            "tool_call",
            json!({
                "name":"bash", "callId":format!("call-{n}"),
                "arguments": json!({"command":format!("echo task-{n}"), "cwd":"src"}).to_string()
            }),
        );
    }

    fn review(&mut self, id: &str) {
        self.event("question", json!({
            "revision":1, "phase":"blocking", "requestId":id, "callId":id,
            "questions":[{"id":"review", "question":"Approve?", "detail":format!("# 方案 {id}\n\n1. 核对范围\n2. 回归测试"),
                "options":[{"label":"Revise"},{"label":"Proceed"}],
                "intent":{"kind":"plan-review", "approve":"Proceed", "callId":id}}]
        }));
    }

    fn settle_plan(&mut self, id: &str, outcome: &str) {
        self.event(
            "plan_review_settled",
            json!({"revision":1,"requestId":id,"callId":id,"outcome":outcome}),
        );
    }
}

#[test]
fn localized_prompt_follows_the_current_language_without_replacing_the_approval() {
    let mut chat = Chat::new();
    chat.tool(0);
    chat.event(
        "approval_request",
        json!({"requestId":"local", "revision":1, "toolName":"bash", "callId":"call-0",
        "reason":"audit", "displayReason":{"zh":"在 /tmp/team 执行", "en":"Run in /tmp/team"}}),
    );
    chat.frame("localized-approval", &["在 /tmp/team 执行", "允许一次"]);
    chat.ctrl('f');
    chat.frame("localized-expanded", &["在 /tmp/team 执行", "cwd"]);
    set_locale(Locale::En);
    let same_size = render(&mut chat.model, 44, 24).frame_text();
    assert!(same_size.contains("Run in /tmp/team") && !same_size.contains("在 /tmp/team 执行"));
    chat.frame("translated-approval", &["Run in /tmp/team", "cwd"]);
    chat.press(KeyCode::Char('2'));
    assert_eq!(chat.action().request_id.as_deref(), Some("local"));
    set_locale(Locale::Zh);
}

#[test]
fn ten_same_name_approvals_are_folded_and_settle_by_binding() {
    let mut chat = Chat::new();
    let arrivals = [7, 2, 9, 4, 0, 8, 1, 5, 3, 6];
    let binding = |n: usize| {
        json!({"requestId":format!("ap-{n}"), "revision":1, "toolName":"bash",
        "callId":format!("call-{n}"), "reason":format!("核验命令 {n}")})
    };
    for n in arrivals {
        chat.event("approval_request", binding(n));
    }
    for n in 0..10 {
        chat.tool(n);
    }
    chat.frame(
        "approvals",
        &[
            "[1/10]",
            "另 9 条折叠",
            "核验命令 7",
            "echo task-7",
            "call-7",
            "▎",
            "Esc 暂放整组",
        ],
    );
    chat.ctrl('f');
    chat.frame("approval-arguments", &["cwd", "核验命令 7", "call-7"]);
    chat.ctrl('c');
    chat.frame("approval-parked", &["已暂放 10 条审批", "Tab 恢复整组"]);
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Esc);
    chat.none();
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Down);
    chat.press(KeyCode::Char('2'));
    let denial = chat.action();
    assert_eq!(denial.r#type, "deny");
    assert_eq!(denial.request_id.as_deref(), Some("ap-2"));
    assert_eq!(denial.approval_key.as_deref(), Some("call-2"));
    assert_eq!(denial.revision, Some(1));
    chat.press(KeyCode::Char('1'));
    chat.none();
    chat.durable(10, "approval_decided", binding(2));
    chat.durable(11, "turn", json!({"turn":1,"reason":{"kind":"completed"}}));
    for (key, value) in [
        ("revision", json!(2)),
        ("callId", json!("call-9")),
        ("requestId", json!("absent")),
    ] {
        let mut stale = binding(2);
        stale[key] = value;
        chat.event("approval_decided", stale);
    }
    chat.frame("approval-receipt-pending", &["[2/10]", "核验命令 2"]);
    for (i, n) in [9, 7, 4, 2, 3, 1, 8, 5, 6].into_iter().enumerate() {
        let mut decision = binding(n);
        decision["outcome"] = json!("rejected");
        chat.event("approval_decided", decision.clone());
        chat.event("approval_decided", decision);
        let text = chat
            .model
            .blocking_lines()
            .into_iter()
            .map(|line| line.to_string())
            .collect::<String>();
        assert!(!text.contains(&format!("核验命令 {n}")), "{text}");
        if i < 8 {
            assert!(text.contains(&format!("/{}]", 9 - i)), "{text}");
        }
    }
    chat.frame("approval-last", &["核验命令 0", "echo task-0"]);
    chat.press(KeyCode::Char('1'));
    let allow = chat.action();
    assert_eq!(allow.r#type, "approve");
    assert_eq!(allow.request_id.as_deref(), Some("ap-0"));
    let mut last = binding(0);
    last["outcome"] = json!("allowed-once");
    chat.event("approval_decided", last);
    assert!(!chat.model.has_pending_approval());
}

#[test]
fn no_guessing_without_a_unique_call_even_when_a_late_tool_arrives() {
    let mut chat = Chat::new();
    chat.tool(1);
    chat.event(
        "approval_request",
        json!({"revision":1,"requestId":"missing","toolName":"bash","reason":"independent"}),
    );
    chat.frame("approval-unverified", &["无法唯一核实参数", "independent"]);
    chat.press(KeyCode::Char('1'));
    assert!(chat.action().approval_key.is_none());
    chat.event(
        "approval_decided",
        json!({"revision":1,"requestId":"missing","outcome":"allowed-once"}),
    );
    for id in ["one", "two"] {
        chat.event(
            "approval_request",
            json!({"revision":1,"requestId":id,"toolName":"bash","callId":"call-2"}),
        );
    }
    chat.event(
        "approval_decided",
        json!({"revision":1,"requestId":"two","callId":"call-2","outcome":"cancelled"}),
    );
    chat.tool(2);
    chat.frame("approval-ambiguous", &["无法唯一核实参数", "call-2"]);
}

#[test]
fn approval_intent_preserves_both_remember_actions_without_free_text() {
    let mut chat = Chat::new();
    chat.event("question", json!({
        "requestId":"permission","revision":1,"phase":"blocking",
        "questions":[{"id":"grant","question":"允许访问吗？","detail":"仅限此项目",
            "options":[{"label":"一次"},{"label":"拒绝"},{"label":"记住允许"},{"label":"记住拒绝"}],
            "intent":{"kind":"approval","approve":"一次","reject":"拒绝",
                "remember":{"approve":"记住允许","reject":"记住拒绝"}}}]
    }));
    chat.frame(
        "approval-intent",
        &["仅限此项目", "记住允许", "记住拒绝", "▎"],
    );
    chat.press(KeyCode::Char('4'));
    chat.frame("approval-intent-preview", &["整组预览", "记住拒绝"]);
    chat.none();
    chat.press(KeyCode::Enter);
    let batch = chat.action().answers.unwrap();
    assert_eq!(batch[0].id, "grant");
    assert_eq!(batch[0].selected, ["记住拒绝"]);
    assert!(batch[0].custom.is_none());
}

#[test]
fn batch_keeps_answer_ids_and_original_labels_through_preview() {
    let mut chat = Chat::new();
    chat.event("question", json!({
        "requestId":"prompt", "revision":1, "phase":"blocking",
        "questions":[
            {"id":"which","question":"处理范围", "options":[{"label":"单文件"},{"label":"当前目录"},{"label":"整个项目"}]},
            {"id":"why","question":"补充说明"}
        ]
    }));
    chat.frame("batch-options", &["处理范围", "整个项目", "▎"]);
    chat.press(KeyCode::Char('3'));
    chat.frame("batch-text", &["补充说明"]);
    chat.press(KeyCode::Char('好'));
    chat.ctrl('c');
    chat.none();
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Enter);
    chat.frame(
        "batch-preview",
        &["整组预览", "整个项目", "好", "Enter 提交整组"],
    );
    chat.none();
    chat.press(KeyCode::Left);
    chat.press(KeyCode::Char('的'));
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Enter);
    let action = chat.action();
    let batch = action.answers.unwrap();
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].id, "which");
    assert_eq!(batch[0].selected, ["整个项目"]);
    assert!(batch[0].custom.is_none());
    assert_eq!(batch[1].id, "why");
    assert_eq!(batch[1].custom.as_deref(), Some("好的"));
    chat.press(KeyCode::Enter);
    chat.none();
}

#[test]
fn timed_draft_moves_to_read_only_then_projection_and_queued_is_not_accepted() {
    let mut chat = Chat::new();
    chat.durable(1, "turn", json!({"turn":1}));
    let question = |id: &str, revision: u32, phase: &str, wake: bool| {
        json!({
            "requestId":id, "revision":revision, "phase":phase, "callId":"ask", "mayWake":wake,
            "questions":[{"id":"what","question":"需要调整范围吗？"}]
        })
    };
    chat.event("question", question("live", 1, "timed", false));
    chat.frame("ask-timed", &["限时提问", "需要调整范围吗"]);
    chat.press(KeyCode::Char('是'));
    chat.press(KeyCode::Enter);
    chat.none();
    chat.event("question_settled", json!({
        "requestId":"live","revision":1,"callId":"ask","outcome":"timeout","nextRequestId":"late"
    }));
    chat.press(KeyCode::Tab);
    chat.frame("foreground-ended", &["只读", "是"]);
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Esc);
    chat.event("question", question("late", 2, "continued", false));
    chat.frame("continued", &["运行中 · 1 个问题待答", "可补答"]);
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Enter);
    chat.frame("late-preview", &["整组预览", "是"]);
    chat.durable(2, "turn", json!({"turn":1,"reason":{"kind":"completed"}}));
    chat.event("question", question("late", 3, "continued", true));
    chat.event("question", question("late", 2, "continued", false));
    chat.frame("wake-warning", &["补答可能唤醒工作"]);
    chat.press(KeyCode::Enter);
    chat.none();
    chat.frame("wake-preview", &["整组预览", "补答可能唤醒工作", "是"]);
    chat.press(KeyCode::Enter);
    let reply = chat.action();
    assert_eq!(reply.request_id.as_deref(), Some("late"));
    assert_eq!(reply.revision, Some(3));
    assert_eq!(reply.approval_key.as_deref(), Some("ask"));
    assert_eq!(reply.answers.unwrap()[0].custom.as_deref(), Some("是"));
    chat.event("question", question("late", 4, "queued", false));
    assert!(chat.model.blocking_parked());
    assert!(!chat.model.blocking_card_visible());
    chat.frame("queued-parked", &["回答待取走", "Tab"]);
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Esc);
    chat.event("question", question("late", 3, "continued", true));
    chat.frame("stale-revision", &["回答待取走"]);
    chat.event("question", question("late", 5, "continued", false));
    chat.press(KeyCode::Tab);
    chat.frame("discarded", &["可补答", "是"]);
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Enter);
    assert_eq!(chat.action().revision, Some(5));
    chat.event("question", question("late", 6, "claimed", false));
    chat.frame("claimed", &["回答已取走", "等待确认"]);
    chat.event(
        "question_settled",
        json!({"requestId":"late","callId":"ask","revision":6,"outcome":"removed"}),
    );
    assert!(!chat.model.has_pending_questions());
}

#[test]
fn a_queued_reply_stays_visible_behind_an_approval_or_plan() {
    let mut chat = Chat::new();
    chat.event(
        "question",
        json!({"requestId":"late", "revision":2, "callId":"ask", "phase":"queued",
        "questions":[{"id":"what","question":"调整范围？"}]}),
    );
    let approval =
        json!({"requestId":"permission", "revision":1, "toolName":"bash", "reason":"检查目录"});
    chat.event("approval_request", approval.clone());
    chat.frame("queued-with-approval", &["回答待取走", "检查目录"]);
    chat.press(KeyCode::Esc);
    chat.frame("queued-with-parked-group", &["回答待取走", "Tab 恢复"]);
    chat.event("approval_decided", approval);
    chat.review("next");
    chat.frame("queued-with-plan", &["回答待取走", "方案 next"]);
    chat.none();
}

#[test]
fn host_clock_is_visible_when_epoch_milliseconds_arrive_as_a_js_double() {
    let mut chat = Chat::new();
    let mut prompt = json!({"requestId":"deadline", "revision":1, "phase":"blocking",
        "questions":[{"id":"what","question":"核对范围"}]});
    chat.event("question", prompt.clone());
    prompt["expiresAt"] = json!(1_798_587_756_460.0_f64);
    chat.event("question", prompt.clone());
    chat.frame("host-clock", &["宿主倒计时", "核对范围"]);
    prompt["held"] = json!(true);
    chat.event("question", prompt);
    chat.frame("host-held", &["宿主已暂停计时"]);
    chat.none();
}

#[test]
fn expired_blocking_question_does_not_submit_or_pause_the_running_agent() {
    let mut chat = Chat::new();
    chat.event(
        "question",
        json!({"requestId":"one", "revision":1, "phase":"blocking", "held":true,
        "questions":[{"id":"choice","question":"确认范围"}]}),
    );
    chat.press(KeyCode::Char('a'));
    chat.press(KeyCode::Enter);
    chat.event(
        "question_settled",
        json!({"requestId":"one","revision":1,"outcome":"expired"}),
    );
    chat.frame("expired", &["已到期", "只读"]);
    assert!(!chat.model.blocking_card_visible());
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Enter);
    chat.frame("expired-draft", &["已到期", "确认范围", "a", "Esc 关闭"]);
    chat.ctrl('c');
    assert!(chat.model.has_pending_questions());
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Esc);
    assert!(!chat.model.has_pending_questions());
    chat.none();
}

#[test]
fn plan_review_read_approve_close_and_interrupt_are_distinct() {
    let mut chat = Chat::new();
    chat.durable(1, "turn", json!({"turn":1}));
    chat.review("one");
    chat.frame(
        "plan-read",
        &[
            "方案 one",
            "核对范围",
            "▎ 阅读原文",
            "1 批准",
            "2 反馈",
            "c 关闭",
            "↑↓ 翻阅",
        ],
    );
    chat.press(KeyCode::Enter);
    assert!(chat.model.presentation().viewer().is_some());
    chat.frame("plan-original", &["方案 one", "核对范围", "回归测试"]);
    chat.press(KeyCode::Esc);
    chat.none();
    chat.press(KeyCode::Tab);
    chat.frame("plan-approve", &["▎ 1 批准", "接纳才退出"]);
    chat.press(KeyCode::Enter);
    let action = chat.action();
    assert_eq!(action.value.as_deref(), Some("approve"));
    assert!(action.text.is_none());
    chat.press(KeyCode::Char('c'));
    chat.none();
    chat.settle_plan("one", "approved");
    chat.frame(
        "plan-await-step",
        &[
            "已交批准",
            "接纳才退出计划模式",
            "Enter 排队发送",
            "Ctrl+Enter 插话发送",
        ],
    );
    set_locale(Locale::En);
    chat.frame("plan-await-step-en", &["Enter queues", "Ctrl+Enter steers"]);
    set_locale(Locale::Zh);
    chat.review("two");
    assert!(chat.model.transient_notice_text().is_none());
    chat.press(KeyCode::Esc);
    chat.none();
    chat.frame("plan-parked", &["计划评审已暂放", "Tab 返回"]);
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Char('c'));
    assert_eq!(chat.action().value.as_deref(), Some("close"));
    chat.settle_plan("two", "closed");
    chat.frame("plan-closed", &["已关闭", "ASK_CANCELLED", "保留计划模式"]);
    chat.review("three");
    chat.settle_plan("three", "interrupted");
    chat.frame("plan-interrupted", &["计划评审已中断", "未作决定"]);
    assert!(!chat.model.has_pending_questions());
    chat.none();
}

#[test]
fn submitted_review_can_be_parked_without_deciding_twice() {
    for interrupt in [false, true] {
        let mut chat = Chat::new();
        chat.review("held");
        chat.press(KeyCode::Tab);
        chat.press(KeyCode::Enter);
        assert_eq!(chat.action().value.as_deref(), Some("approve"));
        if interrupt {
            chat.ctrl('c');
        } else {
            chat.press(KeyCode::Esc);
        }
        assert!(!chat.model.card_keyboard());
        assert!(chat.model.has_pending_questions());
        chat.frame("held-plan", &["计划评审已暂放", "Tab 返回"]);
        chat.settle_plan("other", "closed");
        chat.press(KeyCode::Tab);
        assert!(chat.model.card_keyboard());
        chat.press(KeyCode::Enter);
        chat.press(KeyCode::Char('c'));
        chat.none();
        chat.settle_plan("held", "approved");
        assert!(!chat.model.has_pending_questions());
    }
}

#[test]
fn plan_review_replacement_keeps_parked_feedback_read_only_until_explicit_insert_and_preview() {
    let mut chat = Chat::new();
    chat.review("old");
    chat.press(KeyCode::Char('2'));
    for ch in "保留开关".chars() {
        chat.press(KeyCode::Char(ch));
    }
    chat.frame(
        "plan-feedback",
        &["保留开关", "Enter 预览", "Ctrl+C 暂放保留"],
    );
    chat.ctrl('c');
    chat.none();
    chat.settle_plan("old", "replaced");
    chat.review("new");
    chat.frame(
        "plan-replaced",
        &["方案 new", "p 查看上份反馈", "▎ 阅读原文"],
    );
    chat.press(KeyCode::Char('p'));
    chat.frame(
        "plan-old-read-only",
        &["上份反馈 · 只读", "保留开关", "i 插入", "y 复制"],
    );
    chat.press(KeyCode::Char('1'));
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Char('y'));
    let copied = chat.action();
    assert_eq!(copied.r#type, "copy");
    assert_eq!(copied.text.as_deref(), Some("保留开关"));
    chat.press(KeyCode::Char('i'));
    chat.press(KeyCode::Char('。'));
    chat.press(KeyCode::Enter);
    chat.frame(
        "plan-preview",
        &["预览本次反馈", "保留开关。", "Enter 提交反馈"],
    );
    chat.none();
    chat.press(KeyCode::Enter);
    let action = chat.action();
    assert_eq!(action.value.as_deref(), Some("continue"));
    assert_eq!(action.request_id.as_deref(), Some("new"));
    assert_eq!(action.approval_key.as_deref(), Some("new"));
    assert_eq!(action.text.as_deref(), Some("保留开关。"));
    chat.settle_plan("new", "feedback");
    chat.frame("plan-feedback-sent", &["本次反馈已提交", "继续规划"]);
}

#[test]
fn plan_review_return_requires_a_live_callback_on_the_original_instance() {
    let mut chat = Chat::new();
    chat.review("old");
    chat.press(KeyCode::Char('2'));
    chat.press(KeyCode::Char('甲'));
    chat.ctrl('c');
    chat.bind("elsewhere", "b", 2);
    chat.review("old");
    assert!(!chat.model.has_pending_questions());
    chat.frame("plan-away", &["work 的计划评审已暂放"]);
    chat.bind("work", "different", 3);
    chat.review("old");
    assert!(!chat.model.has_pending_questions());
    chat.bind("work", "a", 4);
    assert!(
        !chat.model.has_pending_questions(),
        "a cache hit cannot restore authority"
    );
    chat.review("old");
    assert!(chat.model.blocking_parked());
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Char('2'));
    chat.frame("plan-same-owner", &["甲", "Enter 预览"]);
    chat.none();
    chat.settle_plan("old", "interrupted");
    chat.review("other");
    chat.press(KeyCode::Char('2'));
    let text = render(&mut chat.model, 44, 24).frame_text();
    assert!(!text.contains("甲"), "{text}");
    chat.press(KeyCode::Char('乙'));
    chat.press(KeyCode::Enter);
    chat.none();
    chat.press(KeyCode::Enter);
    let action = chat.action();
    assert_eq!(action.generation, Some(4));
    assert_eq!(action.text.as_deref(), Some("乙"));
    assert_eq!(action.request_id.as_deref(), Some("other"));
}

#[test]
fn progress_tools_and_final_reply_keep_their_real_order_in_both_modes() {
    for mode in ["fullscreen", "minimal"] {
        for with_progress in [true, false] {
            let mut chat = Chat::new();
            chat.model
                .apply(&control("screen_mode", json!({"mode":mode})));
            chat.durable(1, "turn", json!({"turn":1}));
            for (index, (message, command)) in
                [("先检查范围", "plan-rows"), ("再核对结果", "verify-rows")]
                    .into_iter()
                    .enumerate()
            {
                let seq = 2 + index as u32 * 5;
                let step = index + 1;
                chat.durable(
                    seq,
                    "step",
                    json!({"turn":1, "step":step, "boundary":"start"}),
                );
                // Each RC.2 step settles the actual message before its tool batch.
                let payload = if with_progress {
                    json!({"content":message})
                } else {
                    json!({})
                };
                chat.durable(seq + 1, "assistant_message", payload);
                chat.durable(
                    seq + 2,
                    "tool_call",
                    json!({
                        "name":"bash", "callId":command, "turn":1, "step":step,
                        "view":{"card":"terminal", "title":format!("echo {command}")}
                    }),
                );
                chat.durable(seq + 3, "tool_result", json!({
                    "name":"bash","callId":command, "turn":1, "step":step,
                    "view":{"card":"terminal", "title":format!("echo {command}"), "output":"row count"}
                }));
                chat.durable(
                    seq + 4,
                    "step",
                    json!({"turn":1, "step":step, "boundary":"end"}),
                );
            }
            chat.durable(12, "step", json!({"turn":1, "step":3, "boundary":"start"}));
            chat.durable(13, "assistant_message", json!({"content":"范围已核对"}));
            chat.durable(14, "step", json!({"turn":1, "step":3, "boundary":"end"}));
            chat.durable(15, "turn", json!({"turn":1,"reason":{"kind":"completed"}}));
            let text = if mode == "minimal" {
                chat.model
                    .peek_commits(44)
                    .into_iter()
                    .flat_map(|b| b.lines)
                    .map(|line| line.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                render(&mut chat.model, 44, 24).frame_text()
            };

            let end = text.find("范围已核对").unwrap_or_else(|| panic!("{text}"));
            assert!(!text.contains('%'), "{text}");
            let command = text.find("plan-rows").unwrap_or_else(|| panic!("{text}"));
            let verify = text.find("verify-rows").unwrap_or_else(|| panic!("{text}"));
            assert!(command < verify && verify < end, "{text}");
            if with_progress {
                let first = text.find("先检查范围").unwrap_or_else(|| panic!("{text}"));
                let second = text.find("再核对结果").unwrap_or_else(|| panic!("{text}"));
                assert!(
                    first < command && command < second && second < verify && verify < end,
                    "{text}"
                );
            } else {
                assert!(
                    !text.contains("先检查范围") && !text.contains("再核对结果"),
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn holding_a_decision_key_cannot_settle_the_next_approval_or_a_new_plan() {
    use crossterm::event::KeyEventKind::{Press, Release, Repeat};
    for ch in ['1', '2', ' ', 'c'] {
        let mut chat = Chat::new();
        let decide = |chat: &mut Chat, kind| {
            handle_key(
                &KeyEvent::new_with_kind(KeyCode::Char(ch), KeyModifiers::NONE, kind),
                &chat.shared,
                &mut chat.input,
                &mut chat.model,
            )
        };
        let approval = |id: &str| json!({"requestId":id, "revision":1, "toolName":"bash"});
        if ch == 'c' {
            chat.review("first");
        } else {
            chat.event("approval_request", approval("first"));
            chat.event("approval_request", approval("second"));
        }
        decide(&mut chat, Press);
        assert_eq!(chat.action().request_id.as_deref(), Some("first"));
        if ch == 'c' {
            chat.settle_plan("first", "closed");
            chat.review("second");
        } else {
            chat.event("approval_decided", approval("first"));
        }
        decide(&mut chat, Repeat);
        decide(&mut chat, Press);
        chat.none();
        chat.frame("decision-key-held", &["松手"]);
        decide(&mut chat, Release);
        decide(&mut chat, Press);
        assert_eq!(chat.action().request_id.as_deref(), Some("second"));
    }
}

#[test]
fn preview_requires_a_fresh_press_and_ignores_paste_or_repeats() {
    use crossterm::event::KeyEventKind::{Press, Release, Repeat};
    for plan in [false, true] {
        let mut chat = Chat::new();
        if plan {
            chat.review("one");
            chat.press(KeyCode::Char('2'));
        } else {
            chat.event(
                "question",
                json!({
                    "requestId":"one","revision":1,"phase":"blocking",
                    "questions":[{"id":"why","question":"Why?"}]
                }),
            );
        }
        chat.press(KeyCode::Char('a'));
        let enter = |chat: &mut Chat, kind| {
            handle_key(
                &KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind),
                &chat.shared,
                &mut chat.input,
                &mut chat.model,
            )
        };
        enter(&mut chat, Press);
        dsh_build_tui::tui::handle_paste("12c\r\n", &mut chat.input, &mut chat.model);
        enter(&mut chat, Press); // A legacy terminal can send repeated CR with no key-up.
        enter(&mut chat, Repeat);
        enter(&mut chat, Release);
        chat.none();
        enter(&mut chat, Press);
        let decision = chat.action();
        if plan {
            assert_eq!(decision.text.as_deref(), Some("a"));
        } else {
            assert_eq!(decision.answers.unwrap()[0].custom.as_deref(), Some("a"));
        }
        enter(&mut chat, Repeat);
        enter(&mut chat, Release);
        chat.none();
    }
}

#[test]
fn independent_batches_can_share_a_question_id_without_sharing_answers() {
    let mut chat = Chat::new();
    for (request, ch) in [("first", 'a'), ("second", 'b')] {
        chat.event(
            "question",
            json!({"requestId":request, "revision":1, "phase":"blocking",
            "questions":[{"id":"same","question":request}]}),
        );
        chat.press(KeyCode::Char(ch));
    }
    chat.ctrl('n');
    chat.frame("first-batch", &["Ctrl+N/P 切换", "first", "a"]);
    chat.press(KeyCode::Enter);
    chat.press(KeyCode::Enter);
    let first = chat.action();
    assert_eq!(first.request_id.as_deref(), Some("first"));
    assert_eq!(first.answers.unwrap()[0].custom.as_deref(), Some("a"));
    chat.event(
        "question_settled",
        json!({"requestId":"first","revision":1,"outcome":"answered"}),
    );
    chat.press(KeyCode::Tab);
    chat.press(KeyCode::Enter);
    chat.press(KeyCode::Enter);
    let second = chat.action();
    assert_eq!(second.request_id.as_deref(), Some("second"));
    assert_eq!(second.answers.unwrap()[0].custom.as_deref(), Some("b"));
}

#[test]
fn scrolling_question_keeps_the_range_and_intact_keys_over_the_long_body() {
    let mut chat = Chat::new();
    chat.event("question", json!({
        "requestId":"long", "revision":1, "phase":"blocking",
        "questions":[{"id":"steps", "question":"阅读检查项", "multiSelect":true,
            "options":(0..26).map(|n| json!({"label":format!("检查项 {n}")})).collect::<Vec<_>>()}]
    }));
    chat.frame("long-question", &["↑↓ 滚动", "检查项 0", "暂放"]);
    chat.press(KeyCode::Char('1'));
    chat.frame("long-preview", &["Enter 提交整组", "检查项 0"]);
    chat.none();
}
