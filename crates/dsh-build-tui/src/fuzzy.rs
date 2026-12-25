//! 最小 subsequence 模糊匹配器。
//!
//! 行为对齐 Grok `slash/matcher.rs:40-99`（nucleo 包装）的三件事：子序列匹
//! 配、评分排序、命中位高亮索引。按 授权边界（rev 7：不装未批依赖）改
//! 自研最小实现——仅 `slash`/shell 补全菜单的消费面，候选量级（命令注册表
//! ≤百、PATH 扫描 ≤200）下 O(N·M) 字符扫描足够，无 incremental 流式需求。
//!
//! 评分语义（对齐 nucleo 的主导项，非逐字复刻）：
//! - 命中序列必须按序出现（大小写折叠后），否则 `None`；
//! - 连续命中段（+8/字符）、词边界命中（+6：串首/`/`/`-`/`_`/`.`/空格后）、
//!   驼峰边界（+4）奖励；
//! - 前置间隙（-1/字符，第一个命中前的距离）与总稀疏度（-1/额外跳跃）惩罚，
//!   前缀命中天然得分最高（与旧 `starts_with` 行为单调兼容）。

/// One fuzzy match: relevance score plus the matched character positions
/// (character indices into the original text, for hit highlighting).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyHit {
    pub score: i64,
    pub indices: Vec<usize>,
}

/// Match `query` as a case-insensitive subsequence of `text`.
///
/// Returns `None` when any query character is missing (no match) or the
/// query is empty after trimming (callers keep their insertion-order path —
/// grok `rank` returns score-0 insertion order for an empty query).
pub fn fuzzy_match(text: &str, query: &str) -> Option<FuzzyHit> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let text_chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text_chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let query_chars: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();

    let mut indices = Vec::with_capacity(query_chars.len());
    let mut score: i64 = 0;
    let mut cursor = 0usize;
    for (qi, qc) in query_chars.iter().enumerate() {
        let start = cursor;
        let found = (start..lower.len()).find(|&ti| lower[ti] == *qc)?;
        // Gap penalty: characters skipped before this hit (not charged before
        // the first hit's own boundary bonus — a late-but-boundary hit can
        // still outrank an early mid-word hit).
        score -= (found - start) as i64;
        // Boundary bonus: hit right after a separator (or at string start).
        let prev = if found == 0 {
            None
        } else {
            Some(lower[found - 1])
        };
        let at_boundary =
            found == 0 || prev.is_some_and(|p| matches!(p, '/' | '-' | '_' | '.' | ' ' | '@'));
        // Camel-hump bonus: lowercase query char matching an uppercase char.
        let at_camel = !at_boundary && text_chars[found].is_uppercase() && qi > 0;
        if at_boundary {
            score += 6;
        } else if at_camel {
            score += 4;
        }
        // Consecutive-run bonus: this hit extends the previous hit's run.
        if qi > 0 && indices.last() == Some(&(found - 1)) {
            score += 8;
        }
        // First-hit prefix bonus: matching from position 0 anchors the
        // legacy prefix behavior at the top of the ranking.
        if qi == 0 && found == 0 {
            score += 4;
        }
        indices.push(found);
        cursor = found + 1;
    }
    Some(FuzzyHit { score, indices })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str, query: &str) -> Option<Vec<usize>> {
        fuzzy_match(text, query).map(|h| h.indices)
    }

    #[test]
    fn subsequence_semantics_match_nucleo_anchors() {
        // grok matcher.rs tests: "ssh" → [0,1,2]; "sw" → [0,4]; "fix s" → miss.
        assert_eq!(hits("ssh-wrap", "ssh"), Some(vec![0, 1, 2]));
        assert_eq!(hits("ssh-wrap", "sw"), Some(vec![0, 4]));
        assert_eq!(fuzzy_match("ssh-wrap", "fix s"), None);
    }

    #[test]
    fn mid_string_memory_finds_what_prefix_filter_missed() {
        // 复现：/fs 想 /fullscreen —— starts_with 零命中，subsequence 命中
        // （「fullscreen」= f·u·l·l·s·…，s 在位 4）。
        let hit = fuzzy_match("fullscreen", "fs").expect("subsequence hit");
        assert_eq!(hit.indices, vec![0, 4]);
    }

    #[test]
    fn ranking_prefers_boundaries_then_prefix_then_compactness() {
        let names = [
            "reset-model",
            "fullscreen",
            "fs",
            "forge-status",
            "settings",
        ];
        let mut ranked: Vec<(&str, i64)> = names
            .iter()
            .filter_map(|n| fuzzy_match(n, "fs").map(|h| (*n, h.score)))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        // `fs` (prefix, exact) tops; `forge-status` 的 s 落在 `-` 词边界次之；
        // `fullscreen` 的 s 在词中（有间隙惩罚）殿后；无 f 的名字不入选。
        assert_eq!(ranked[0].0, "fs");
        assert_eq!(ranked[1].0, "forge-status");
        assert_eq!(ranked[2].0, "fullscreen");
        assert_eq!(ranked.len(), 3);
    }

    #[test]
    fn case_folding_and_highlight_indices_are_display_relative() {
        let hit = fuzzy_match("FullScreen", "fs").expect("case-insensitive");
        assert_eq!(hit.indices, vec![0, 4]);
    }

    #[test]
    fn empty_query_defers_to_caller_insertion_order() {
        assert!(fuzzy_match("anything", "").is_none());
        assert!(fuzzy_match("anything", "   ").is_none());
    }
}
