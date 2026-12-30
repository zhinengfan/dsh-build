use super::*;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    Idle,
    Changing,
    Saving,
    Changed,
    Conflict,
    CurrentOnly,
    RootFailed,
    Unconfirmed,
    Stale,
    Failed,
    Saved,
    Overridden,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModeSnapshot {
    revision: u32,
    profile: String,
    access: String,
    default_enabled: Option<bool>,
    target: Option<bool>,
    stage: Stage,
    reason: Option<String>,
    detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModeDialog {
    Preview {
        target: bool,
        revision: u32,
        revised: bool,
        default_only: bool,
    },
    Receipt(u32),
}

fn state(enabled: bool) -> &'static str {
    if enabled {
        label("On", "开启")
    } else {
        label("Off", "关闭")
    }
}

impl TeamPanel {
    pub(super) fn mode_change(&self) -> Option<ModeChange> {
        let team = &self.board.team;
        let mode = team.mode.as_ref()?;
        if self.tab != Tab::Members
            || self.is_member()
            || !team.available
            || team.saving
            || matches!(self.mode_dialog, Some(ModeDialog::Receipt(sent)) if sent == mode.revision)
        {
            return None;
        }
        Some(if team.enabled {
            ModeChange::Disable
        } else {
            ModeChange::Enable
        })
    }

    pub(super) fn preview_mode(&mut self, change: ModeChange) -> Navigation {
        if let Some(mode) = &self.board.team.mode {
            self.mode_dialog = Some(ModeDialog::Preview {
                target: matches!(change, ModeChange::Enable),
                revision: mode.revision,
                revised: false,
                default_only: false,
            });
            self.reset_detail_scroll();
        }
        Navigation::Stay
    }

    pub(super) fn sync_mode(&mut self) {
        let (Some(dialog), Some(mode)) = (self.mode_dialog, &self.board.team.mode) else {
            return;
        };
        let preview = match dialog {
            ModeDialog::Preview {
                target,
                revision,
                default_only,
                ..
            } if revision != mode.revision => Some((target, default_only)),
            ModeDialog::Receipt(sent)
                if sent != mode.revision
                    && matches!(mode.stage, Stage::Changed | Stage::Conflict) =>
            {
                mode.target
                    .map(|target| (target, mode.stage == Stage::Conflict))
            }
            _ => None,
        };
        if let Some((target, default_only)) = preview {
            self.mode_dialog = Some(ModeDialog::Preview {
                target,
                default_only,
                revision: mode.revision,
                revised: true,
            });
            self.reset_detail_scroll();
        }
    }

    pub(super) fn can_retry_default(&self) -> bool {
        self.mode_change().is_some()
            && self.board.team.mode.as_ref().is_some_and(|mode| {
                mode.stage == Stage::Failed
                    && mode.access == "available"
                    && mode.target == Some(self.board.team.enabled)
            })
    }

    pub(super) fn submit_mode(&mut self, scope: &str) -> Navigation {
        let Some(mode) = &self.board.team.mode else {
            return Navigation::Stay;
        };
        let mut action = TuiAction::cancel();
        action.r#type = "team-mode".into();
        action.scope = Some(scope.into());
        action.revision = Some(mode.revision);
        self.mode_dialog = Some(ModeDialog::Receipt(mode.revision));
        self.reset_detail_scroll();
        Navigation::Send(self.stamp(action))
    }

    fn confirm_scope(&self) -> Option<&'static str> {
        let ModeDialog::Preview {
            target,
            revision,
            default_only,
            ..
        } = self.mode_dialog?
        else {
            return None;
        };
        self.mode_change()?;
        let team = &self.board.team;
        let mode = team.mode.as_ref()?;
        if mode.revision != revision {
            return None;
        }
        if default_only {
            return (target == team.enabled
                && mode.target == Some(target)
                && mode.stage == Stage::Conflict
                && mode.access == "available")
                .then_some("confirm-default");
        }
        (target != team.enabled).then_some(if target { "enable" } else { "disable" })
    }

    pub(super) fn mode_key(&mut self, key: &KeyEvent) -> Navigation {
        if !key.modifiers.is_empty() || key.kind != KeyEventKind::Press {
            return Navigation::Stay;
        }
        match key.code {
            KeyCode::Esc => {
                self.mode_dialog = None;
                self.reset_detail_scroll();
            }
            KeyCode::Down => self.scroll_detail_by(1),
            KeyCode::Up => self.scroll_detail_by(-1),
            KeyCode::PageDown => self.scroll_detail_by(self.detail_page as isize),
            KeyCode::PageUp => self.scroll_detail_by(-(self.detail_page as isize)),
            KeyCode::Enter => {
                if let Some(scope) = self.confirm_scope() {
                    return self.submit_mode(scope);
                }
            }
            KeyCode::Char('r')
                if matches!(self.mode_dialog, Some(ModeDialog::Receipt(_)))
                    && self.can_retry_default() =>
            {
                return self.submit_mode("retry-default");
            }
            KeyCode::Char('m') if matches!(self.mode_dialog, Some(ModeDialog::Receipt(_))) => {
                if let Some(change) = self.mode_change() {
                    return self.preview_mode(change);
                }
            }
            _ => {}
        }
        Navigation::Stay
    }

    pub(super) fn mode_hint(&self) -> Option<&'static str> {
        if self.tab != Tab::Members || self.is_member() {
            return None;
        }
        match self.board.team.mode.as_ref()?.stage {
            Stage::Unconfirmed => Some(label(
                "Current tree active · persistence unconfirmed",
                "当前树已生效，持久化未确认",
            )),
            Stage::Failed if self.can_retry_default() => Some(label(
                "Default not saved · r Retry default only",
                "新根默认未保存 · r 仅重试默认",
            )),
            Stage::Changing | Stage::Saving => Some(label("Saving Team…", "正在保存 Team…")),
            Stage::Unknown => Some(label("New root default unconfirmed", "新根默认值未确认")),
            _ => None,
        }
    }

    pub(crate) fn mode_document(&self) -> Option<(String, String, String)> {
        let dialog = self.mode_dialog?;
        let team = &self.board.team;
        let title = label(
            "Team · Current tree and new roots",
            "Team · 当前树与新根默认值",
        );
        let back = label("Esc Back", "Esc 返回");
        let stale = label(
            "Cannot verify current tree. Check again.",
            "无法核实当前树，请返回核对状态。",
        );
        let Some(mode) = team.mode.as_ref().filter(|_| team.available) else {
            return Some((title.into(), stale.into(), back.into()));
        };
        let current = state(team.enabled);
        let default = mode
            .default_enabled
            .map(state)
            .unwrap_or(label("Unknown", "未知"));
        let mut lines = vec![format!("{} {}", label("Profile", "配置"), mode.profile)];
        let first = label("1  Current tree", "第 1 步  当前树");
        let second = label("2  New root default", "第 2 步  新根默认");
        let mut footer = back;
        match dialog {
            ModeDialog::Preview {
                target,
                default_only,
                revised,
                ..
            } => {
                if revised {
                    lines.push(
                        label(
                            "Settings changed. Review your choice again.",
                            "设置已变化，已保留选择，请重新确认。",
                        )
                        .into(),
                    );
                }
                let selected = state(target);
                if default_only {
                    lines.push(format!(
                        "{first}  {current} · {}",
                        label("unchanged", "保持不变")
                    ));
                } else {
                    lines.push(format!("{first}  {current} → {selected}"));
                }
                if mode.access == "available" {
                    lines.push(format!("{second}  {default} → {selected}"));
                } else {
                    lines.push(format!("{second}  {default} · {}", label("skip", "跳过")));
                    lines.push(label("Change current tree only.", "仅修改当前树。").into());
                }
                if !target && !default_only {
                    lines.push(
                        label(
                            "Turning off keeps members and tasks.",
                            "关闭 Team 会保留已有成员和任务。",
                        )
                        .into(),
                    );
                }
                if self.confirm_scope().is_some() {
                    footer = label("Enter Confirm · Esc Back", "Enter 确认 · Esc 返回");
                } else {
                    lines.push(stale.into());
                }
            }
            ModeDialog::Receipt(sent) => {
                lines.push(format!("{first}  {current}"));
                lines.push(format!("{second}  {default}"));
                let stage = if sent == mode.revision {
                    Stage::Changing
                } else {
                    mode.stage
                };
                let note = match stage {
                    Stage::Changing => label("Waiting for confirmation…", "正在等待确认…"),
                    Stage::Saving => label(
                        "Current tree active. Saving default…",
                        "当前树已生效，正在保存新根默认值…",
                    ),
                    Stage::RootFailed => label(
                        "Current tree unchanged. Default skipped.",
                        "当前树修改失败，未写入默认值。",
                    ),
                    Stage::Unconfirmed => label(
                        "Tree active. Persistence unconfirmed. Default skipped.",
                        "当前树生效，持久化未确认。未写默认值。",
                    ),
                    Stage::Failed | Stage::CurrentOnly => label(
                        "Current session active. New session default not saved.",
                        "当前会话已生效，新会话默认值未保存",
                    ),
                    Stage::Saved => label(
                        "Current tree active. Default saved.",
                        "当前树已生效，新根默认值已保存。",
                    ),
                    Stage::Overridden => label(
                        "Default saved but overridden.",
                        "新根默认值已保存，实际值由其他设置覆盖。",
                    ),
                    Stage::Unknown => label(
                        "Current tree active. Default write unconfirmed.",
                        "当前树已生效，新根默认值写入未确认。",
                    ),
                    Stage::Stale => stale,
                    _ => label(
                        "Settings changed. Check the current values.",
                        "设置已变化，请核对当前值。",
                    ),
                };
                lines.push(note.into());
                if let Some(detail) = &mode.detail {
                    lines.push(detail.clone());
                }
                if self.can_retry_default() {
                    lines.push(
                        label(
                            "r retries only the default. The current tree stays unchanged.",
                            "r 仅重试新根默认值，当前树保持不变。",
                        )
                        .into(),
                    );
                    footer = label(
                        "r Retry · m Team · Esc Back",
                        "r 重试默认 · m 开关 · Esc 返回",
                    );
                } else if self.mode_change().is_some() && sent != mode.revision {
                    footer = label("m Team · Esc Back", "m 开关 · Esc 返回");
                }
            }
        }
        if let Some(reason) = &mode.reason {
            lines.push(reason.clone());
        }
        lines.push(
            label(
                "Resumed sessions keep their own choice.",
                "恢复旧会话时沿用原选择。",
            )
            .into(),
        );
        Some((title.into(), lines.join("\n"), footer.into()))
    }
}
