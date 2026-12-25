use serde::Deserialize;

use crate::i18n::{k, tr, tw};
use crate::tui::TimelineModel;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum GoalPhase {
    Active,
    Paused,
    Blocked,
    Complete,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Activation {
    Armed,
    Disarmed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalStatus<'a> {
    objective: &'a str,
    rounds_started: u64,
    max_goal_rounds: u64,
    phase: GoalPhase,
    activation: Activation,
    blocked_reason: Option<&'a str>,
}

impl GoalStatus<'_> {
    fn phase(&self) -> &'static str {
        tr(match self.phase {
            GoalPhase::Active => k::GOAL_PHASE_ACTIVE,
            GoalPhase::Paused => k::GOAL_PHASE_PAUSED,
            GoalPhase::Blocked => k::GOAL_PHASE_BLOCKED,
            GoalPhase::Complete => k::GOAL_PHASE_COMPLETE,
        })
    }

    fn activation(&self) -> &'static str {
        tr(match self.activation {
            Activation::Armed => k::GOAL_ARMED,
            Activation::Disarmed => k::GOAL_DISARMED,
        })
    }

    fn rounds(&self) -> String {
        format!("{}/{}", self.rounds_started, self.max_goal_rounds)
    }

    fn detail(&self) -> String {
        let mut detail = format!(
            "{}\n\n{} · {} · {}",
            printable(self.objective, true),
            self.phase(),
            tw!(k::GOAL_ROUNDS, "rounds" => self.rounds()),
            self.activation(),
        );
        if let Some(reason) = self.blocked_reason {
            detail.push_str("\n\n");
            detail.push_str(&printable(reason, true));
        }
        if matches!(self.activation, Activation::Disarmed)
            && !matches!(self.phase, GoalPhase::Complete)
            && self.rounds_started < self.max_goal_rounds
        {
            detail.push_str("\n\n");
            detail.push_str(tr(k::GOAL_RESUME));
        }
        detail
    }
}

fn printable(text: &str, multiline: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' if !multiline => Some(' '),
            '\n' => Some('\n'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

impl TimelineModel {
    pub(crate) fn plan_status_label(&self) -> Option<&'static str> {
        let plan = self.status_snapshot.as_ref()?.values.get("plan")?;
        let active = plan.get("active")?.as_bool()?;
        let label = match plan.get("pending").and_then(|pending| pending.as_bool()) {
            Some(true) => k::PLAN_PENDING_ON,
            Some(false) => k::PLAN_PENDING_OFF,
            None if active => k::PLAN_ACTIVE,
            None => return None,
        };
        Some(tr(label))
    }

    fn goal_status(&self) -> Option<GoalStatus<'_>> {
        GoalStatus::deserialize(self.status_snapshot.as_ref()?.values.get("goal")?).ok()
    }

    pub(crate) fn goal_status_label(&self) -> Option<String> {
        let goal = self.goal_status()?;
        Some(format!(
            "{} {} · {} · {} · {}",
            tr(k::GOAL_NAME),
            goal.rounds(),
            match (&goal.phase, &goal.activation) {
                (GoalPhase::Active, Activation::Armed) => tr(k::GOAL_PHASE_READY),
                (GoalPhase::Active, Activation::Disarmed) => tr(k::GOAL_PHASE_REOPENED),
                _ => goal.phase(),
            },
            tr(k::GOAL_DETAIL_KEY),
            printable(goal.objective, false),
        ))
    }

    pub(crate) fn open_goal_detail(&mut self) -> bool {
        let Some(goal) = self.goal_status() else {
            return false;
        };
        let body = goal.detail();
        self.presentation_mut()
            .open_text_viewer(tr(k::GOAL_NAME), body);
        self.dirty = true;
        true
    }
}
