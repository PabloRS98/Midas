use regex::Regex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoRule {
    pub id: i64,
    pub usuario_id: i64,
    pub name: String,
    pub pattern: String,
    pub match_type: String,
    pub category_id: Option<i64>,
    pub rename_to: Option<String>,
    pub tag_id: Option<i64>,
    pub priority: i32,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMatch {
    pub rule_id: i64,
    pub category_id: Option<i64>,
    pub rename_to: Option<String>,
    pub tag_id: Option<i64>,
}

/// Evaluate a slice of prioritized rules against a transaction description.
pub fn match_rules(rules: &[AutoRule], description: &str) -> Option<RuleMatch> {
    let desc_lower = description.to_ascii_lowercase();
    for rule in rules {
        if !rule.active {
            continue;
        }
        let pat = rule.pattern.trim();
        if pat.is_empty() {
            continue;
        }
        let matched = match rule.match_type.as_str() {
            "exact" => desc_lower == pat.to_ascii_lowercase(),
            "starts_with" => desc_lower.starts_with(&pat.to_ascii_lowercase()),
            "regex" => Regex::new(pat)
                .map(|re| re.is_match(description))
                .unwrap_or(false),
            _ => desc_lower.contains(&pat.to_ascii_lowercase()),
        };
        if matched {
            return Some(RuleMatch {
                rule_id: rule.id,
                category_id: rule.category_id,
                rename_to: rule.rename_to.clone(),
                tag_id: rule.tag_id,
            });
        }
    }
    None
}

/// Load active rules for `usuario_id` ordered by ascending `priority`, then `id`.
pub fn load_rules(conn: &Connection, usuario_id: i64) -> Result<Vec<AutoRule>> {
    let mut stmt = conn.prepare(
        "SELECT id, usuario_id, name, pattern, match_type, category_id, rename_to, tag_id, priority, active
         FROM auto_rules WHERE usuario_id = ?1 AND active = 1 ORDER BY priority ASC, id ASC",
    )?;
    let rows = stmt.query_map([usuario_id], |r| {
        Ok(AutoRule {
            id: r.get(0)?,
            usuario_id: r.get(1)?,
            name: r.get(2)?,
            pattern: r.get(3)?,
            match_type: r.get(4)?,
            category_id: r.get(5)?,
            rename_to: r.get(6)?,
            tag_id: r.get(7)?,
            priority: r.get(8)?,
            active: r.get::<_, i64>(9)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Bulk-apply all active rules to existing uncategorized (or all) transactions for `usuario_id`.
/// Returns the number of transactions updated.
pub fn apply_rules_bulk(
    conn: &Connection,
    usuario_id: i64,
    only_uncategorized: bool,
) -> Result<usize> {
    let rules = load_rules(conn, usuario_id)?;
    if rules.is_empty() {
        return Ok(0);
    }

    let sql = if only_uncategorized {
        "SELECT id, description, category_id FROM transactions WHERE usuario_id = ?1 AND deleted_at IS NULL AND category_id IS NULL"
    } else {
        "SELECT id, description, category_id FROM transactions WHERE usuario_id = ?1 AND deleted_at IS NULL"
    };

    let mut txs: Vec<(i64, String, Option<i64>)> = Vec::new();
    {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([usuario_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for r in rows {
            txs.push(r?);
        }
    }

    let mut updated = 0usize;
    for (tx_id, desc, cur_cat) in txs {
        if let Some(m) = match_rules(&rules, &desc) {
            let new_cat = m.category_id.or(cur_cat);
            let new_desc = m.rename_to.unwrap_or_else(|| desc.clone());
            if new_cat != cur_cat || new_desc != desc {
                conn.execute(
                    "UPDATE transactions SET category_id = ?1, description = ?2 WHERE id = ?3",
                    params![new_cat, new_desc, tx_id],
                )?;
                updated += 1;
            }
            if let Some(tag_id) = m.tag_id {
                conn.execute(
                    "INSERT OR IGNORE INTO transaction_tags (transaction_id, tag_id) VALUES (?1, ?2)",
                    params![tx_id, tag_id],
                )?;
            }
        }
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_priority_and_regex() {
        let rules = vec![
            AutoRule {
                id: 1,
                usuario_id: 1,
                name: "Super".to_string(),
                pattern: r"^MERCADONA\s+\d+".to_string(),
                match_type: "regex".to_string(),
                category_id: Some(10),
                rename_to: Some("Mercadona".to_string()),
                tag_id: None,
                priority: 10,
                active: true,
            },
            AutoRule {
                id: 2,
                usuario_id: 1,
                name: "Fallback".to_string(),
                pattern: "mercadona".to_string(),
                match_type: "contains".to_string(),
                category_id: Some(20),
                rename_to: None,
                tag_id: None,
                priority: 100,
                active: true,
            },
        ];
        let m = match_rules(&rules, "MERCADONA 412 MADRID").unwrap();
        assert_eq!(m.rule_id, 1);
        assert_eq!(m.category_id, Some(10));
        assert_eq!(m.rename_to.as_deref(), Some("Mercadona"));
    }
}
