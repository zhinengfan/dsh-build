use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Counts {
    members: usize,
    one_shot: usize,
    external: usize,
}

impl Board {
    pub(super) fn member_count(&self) -> usize {
        self.counts
            .as_ref()
            .map_or(self.work.subagents.len(), |counts| counts.members)
    }

    pub(in crate::tui::team) fn interactive(&self, id: &str) -> Option<&SubagentSnapshot> {
        self.work.subagents.iter().find(|member| {
            member.kind == "child"
                && member.id == id
                && member.mode == "continuable"
                && member.can_send
        })
    }
}

impl TeamPanel {
    pub(super) fn member_summary(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let mut push = |text: String, style| {
            lines.push(Line::styled(selection::truncate(&text, width), style))
        };
        if let Some(counts) = &self.board.counts {
            let mut text = format!(
                "{} 1 · {} {} · {} {}",
                label("Root", "根"),
                label("Members", "成员"),
                counts.members,
                label("Tasks", "任务"),
                self.board.team.tasks.len()
            );
            if counts.one_shot > 0 {
                let once = format!("{} {}", label("One-shot", "含一次性"), counts.one_shot);
                let combined = format!("{text} · {once}");
                if selection::display_width(&combined) <= width {
                    text = combined;
                } else {
                    push(text, theme::tool_object_style());
                    text = once;
                }
            }
            if self.board.team.available {
                let with_mode = format!(
                    "{text} · {}",
                    if self.board.team.enabled {
                        label("Team on", "Team 开")
                    } else {
                        label("Team off", "Team 关")
                    }
                );
                if selection::display_width(&with_mode) <= width {
                    text = with_mode;
                }
            }
            push(text, theme::tool_object_style());
            if counts.external > 0 {
                push(
                    format!(
                        "{} {}",
                        label("External delegations", "外部委派"),
                        counts.external
                    ),
                    theme::tool_object_style(),
                );
            }
        }
        if let Some(Row::Member(member)) = self.active_row() {
            if let Some(result) = &member.result {
                let mut text = format!("{} · {}", label("Result", "结果"), result.stop_reason);
                if let Some(output) = result.text.as_deref().filter(|s| !s.trim().is_empty()) {
                    text.push_str(" · ");
                    text.push_str(&output.split_whitespace().collect::<Vec<_>>().join(" "));
                } else if result.has_output == Some(false) {
                    text.push_str(label(" · No output", " · 无输出"));
                } else if result.has_output == Some(true) {
                    text.push_str(label(" · See record", " · 查看记录"));
                }
                push(text, theme::primary_text());
            }
            if member.provider.as_deref() == Some("fork") {
                push(
                    label(
                        "fork omits active step and pending input",
                        "fork 仅继承记录，不含进行中步骤和父待发",
                    )
                    .into(),
                    theme::tool_object_style(),
                );
            }
        }
        lines
    }
}

impl SubagentSnapshot {
    pub(super) fn source_label(&self, compact: bool) -> String {
        let access = match self.mode.as_str() {
            "continuable" if self.can_send => label("Chat", "可续聊"),
            "one-shot" => label("One-shot · Read only", "一次性 · 只读"),
            "external" => label("External · Read only", "外部 · 只读"),
            _ => label("Read only", "只读"),
        };
        let provider = match self.provider.as_deref() {
            Some("spawn") if !compact => label("Independent spawn · ", "独立 spawn · "),
            Some("spawn") => "spawn · ",
            Some("fork") => "fork · ",
            _ => "",
        };
        format!("{provider}{access}")
    }
}
