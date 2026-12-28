//! Per-controller default resolution policy for the singleton auto-enabled headless virtual
//! display (`KuKu Headless Display` on macOS, `KuKu-VirtualDisplay` on Windows).
//!
//! Strictly reuses the existing headless virtual display singleton: it never spawns extra
//! virtual displays, never disables physical monitors, and uses zero private OS APIs.

use serde::{Deserialize, Serialize};

const OS_SUFFIXES: &[&str] = &[
    " (macOS)",
    " (Windows)",
    " (iOS)",
    " (iPadOS)",
    " (Android)",
    " (Linux)",
    " (HarmonyOS)",
];

pub const MIN_HEADLESS_CTRL_DIM: u32 = 320;
pub const MAX_HEADLESS_CTRL_DIM: u32 = 16384;
pub const MIN_HEADLESS_CTRL_WIDTH: u32 = 800;
pub const MAX_HEADLESS_CTRL_WIDTH: u32 = 3840;
pub const MIN_HEADLESS_CTRL_HEIGHT: u32 = 600;
pub const MAX_HEADLESS_CTRL_HEIGHT: u32 = 2160;
pub const MAX_HEADLESS_CTRL_NAME_BYTES: usize = 128;
pub const MAX_HEADLESS_CTRL_RULES: usize = 64;

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim().to_owned()
}

fn default_true() -> bool {
    true
}

/// Persisted rule mapping a controller device name to a default headless virtual display preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadlessControllerResolutionRule {
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default = "default_true")]
    pub hi_dpi: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Resolved target preset for the active headless virtual display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadlessControllerPresetMatch {
    pub session_id: String,
    pub rule_name: String,
    pub width: u32,
    pub height: u32,
    pub hi_dpi: bool,
}

/// Controller name discovered from active sessions or `security_audit.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredHeadlessController {
    pub name: String,
    pub platform: String,
}

/// Status snapshot exposed to the Settings UI inside the Virtual Display card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HeadlessControllerResolutionStatus {
    pub supported: bool,
    pub rules: Vec<HeadlessControllerResolutionRule>,
    pub active_rule_name: Option<String>,
    pub active_width: u32,
    pub active_height: u32,
    pub active_hi_dpi: bool,
    pub last_error: Option<String>,
    pub discovered_controllers: Vec<DiscoveredHeadlessController>,
}

/// Strips trailing OS platform suffixes (e.g. `"mbp14 (macOS)"` -> `"mbp14"`).
pub fn normalize_controller_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    for suffix in OS_SUFFIXES {
        let suffix_lower = suffix.to_ascii_lowercase();
        if lower.ends_with(&suffix_lower) {
            return trimmed[..trimmed.len() - suffix.len()].trim().to_owned();
        }
    }
    trimmed.to_owned()
}

/// Case-insensitive comparison over normalized controller names.
pub fn controller_names_match(a: &str, b: &str) -> bool {
    let na = normalize_controller_name(a);
    let nb = normalize_controller_name(b);
    !na.is_empty() && !nb.is_empty() && na.eq_ignore_ascii_case(&nb)
}

/// Clamps `(width, height)` proportionally to unified even virtual-display bounds
/// (`width <= 3840`, `height <= 2160`, matching `compute_virtual_display_initial_dims`)
/// or returns `None` when unspecified/invalid (`0x0`).
pub fn sanitize_preset_dims(width: u32, height: u32) -> Option<(u32, u32)> {
    if !(MIN_HEADLESS_CTRL_DIM..=MAX_HEADLESS_CTRL_DIM).contains(&width)
        || !(MIN_HEADLESS_CTRL_DIM..=MAX_HEADLESS_CTRL_DIM).contains(&height)
    {
        return None;
    }
    let mut w = width as f64;
    let mut h = height as f64;
    if w > MAX_HEADLESS_CTRL_WIDTH as f64 {
        let scale = (MAX_HEADLESS_CTRL_WIDTH as f64) / w;
        w = MAX_HEADLESS_CTRL_WIDTH as f64;
        h *= scale;
    }
    if h > MAX_HEADLESS_CTRL_HEIGHT as f64 {
        let scale = (MAX_HEADLESS_CTRL_HEIGHT as f64) / h;
        h = MAX_HEADLESS_CTRL_HEIGHT as f64;
        w *= scale;
    }
    let out_w = (w.round() as u32).clamp(MIN_HEADLESS_CTRL_WIDTH, MAX_HEADLESS_CTRL_WIDTH) & !1;
    let out_h =
        (h.round() as u32).clamp(MIN_HEADLESS_CTRL_HEIGHT, MAX_HEADLESS_CTRL_HEIGHT) & !1;
    Some((out_w, out_h))
}

/// Normalizes, deduplicates, clamps dimensions/names, and bounds persisted rules.
pub fn sanitize_rules(
    rules: Vec<HeadlessControllerResolutionRule>,
) -> Vec<HeadlessControllerResolutionRule> {
    let mut out: Vec<HeadlessControllerResolutionRule> = Vec::new();
    for mut rule in rules {
        if out.len() >= MAX_HEADLESS_CTRL_RULES {
            break;
        }
        rule.name = truncate_utf8_bytes(
            &normalize_controller_name(&rule.name),
            MAX_HEADLESS_CTRL_NAME_BYTES,
        );
        if rule.name.is_empty() {
            continue;
        }
        if rule.width != 0 || rule.height != 0 {
            match sanitize_preset_dims(rule.width, rule.height) {
                Some((w, h)) => {
                    rule.width = w;
                    rule.height = h;
                }
                None => {
                    rule.width = 0;
                    rule.height = 0;
                }
            }
        }
        if out
            .iter()
            .any(|existing| controller_names_match(&existing.name, &rule.name))
        {
            continue;
        }
        out.push(rule);
    }
    out
}

/// Finds the enabled rule with a valid non-zero resolution matching `client_name`.
pub fn find_matching_rule<'a>(
    rules: &'a [HeadlessControllerResolutionRule],
    client_name: &str,
) -> Option<(&'a HeadlessControllerResolutionRule, (u32, u32))> {
    let rule = rules
        .iter()
        .find(|r| r.enabled && controller_names_match(&r.name, client_name))?;
    let dims = sanitize_preset_dims(rule.width, rule.height)?;
    Some((rule, dims))
}

/// Parses `(name, platform)` from `security_audit.jsonl` `session_connected` detail:
/// `"client=<name> platform=<plat> peer=... relay=..."`.
pub fn parse_controller_from_audit_detail(detail: &str) -> Option<DiscoveredHeadlessController> {
    let after_client = detail.strip_prefix("client=")?;
    let (raw_name, rest) = after_client.split_once(" platform=")?;
    let name = normalize_controller_name(raw_name);
    if name.is_empty() {
        return None;
    }
    let platform = rest
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    Some(DiscoveredHeadlessController { name, platform })
}

/// Merges newly discovered controller names with `0x0` resolution without overwriting existing rules.
pub fn merge_discovered_controllers(
    existing: &[HeadlessControllerResolutionRule],
    discovered: &[DiscoveredHeadlessController],
) -> (Vec<HeadlessControllerResolutionRule>, usize) {
    let mut merged = existing.to_vec();
    let mut added = 0usize;
    for item in discovered {
        if merged.len() >= MAX_HEADLESS_CTRL_RULES {
            break;
        }
        let name = truncate_utf8_bytes(
            &normalize_controller_name(&item.name),
            MAX_HEADLESS_CTRL_NAME_BYTES,
        );
        if name.is_empty() {
            continue;
        }
        if merged
            .iter()
            .any(|r| controller_names_match(&r.name, &name))
        {
            continue;
        }
        merged.push(HeadlessControllerResolutionRule {
            name,
            width: 0,
            height: 0,
            hi_dpi: true,
            enabled: true,
        });
        added += 1;
    }
    (merged, added)
}

/// Resolves the active preset from an ordered list of `(session_id, client_name)` entries
/// ordered oldest-to-newest (last-connected-wins).
pub fn resolve_preset_from_sessions<'a, I>(
    sessions_oldest_first: I,
    rules: &[HeadlessControllerResolutionRule],
) -> Option<HeadlessControllerPresetMatch>
where
    I: DoubleEndedIterator<Item = (&'a str, &'a str)>,
{
    for (sid, client_name) in sessions_oldest_first.rev() {
        let sid = sid.trim();
        let client_name = client_name.trim();
        if sid.is_empty() || client_name.is_empty() {
            continue;
        }
        if let Some((rule, (width, height))) = find_matching_rule(rules, client_name) {
            return Some(HeadlessControllerPresetMatch {
                session_id: sid.to_owned(),
                rule_name: rule.name.clone(),
                width,
                height,
                hi_dpi: rule.hi_dpi,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rule(
        name: &str,
        width: u32,
        height: u32,
        hi_dpi: bool,
        enabled: bool,
    ) -> HeadlessControllerResolutionRule {
        HeadlessControllerResolutionRule {
            name: name.to_owned(),
            width,
            height,
            hi_dpi,
            enabled,
        }
    }

    #[test]
    fn normalizes_names_and_matches_case_insensitively() {
        assert_eq!(normalize_controller_name("mbp14 (macOS)"), "mbp14");
        assert_eq!(normalize_controller_name(" iPad Air (iPadOS) "), "iPad Air");
        assert!(controller_names_match("MBP14", "mbp14 (macOS)"));
        assert!(!controller_names_match("", "mbp14"));
    }

    #[test]
    fn clamps_landscape_and_portrait_dims_preserving_aspect_ratio() {
        assert_eq!(sanitize_preset_dims(0, 0), None);
        assert_eq!(sanitize_preset_dims(2360, 1640), Some((2360, 1640)));
        assert_eq!(sanitize_preset_dims(2361, 1641), Some((2360, 1640)));
        assert_eq!(sanitize_preset_dims(1206, 2622), Some((994, 2160)));
        assert_eq!(sanitize_preset_dims(2500, 5000), Some((1080, 2160)));
        assert_eq!(sanitize_preset_dims(5120, 2880), Some((3840, 2160)));
    }

    #[test]
    fn sanitizes_rules_clamping_dims_and_utf8_name_bytes() {
        let long_name = "中".repeat(60); // 180 bytes
        let rules = sanitize_rules(vec![
            mk_rule(&long_name, 5120, 2880, true, true),
            mk_rule("iPhone", 1206, 2622, false, true),
        ]);
        assert_eq!(rules.len(), 2);
        assert!(rules[0].name.len() <= MAX_HEADLESS_CTRL_NAME_BYTES);
        assert_eq!((rules[0].width, rules[0].height), (3840, 2160));
        assert_eq!((rules[1].width, rules[1].height), (994, 2160));
    }

    #[test]
    fn merges_discovered_controllers_preserving_configured_rules() {
        let existing = vec![mk_rule("iPad Pro", 2752, 2064, true, true)];
        let discovered = vec![
            DiscoveredHeadlessController {
                name: "iPad Pro (iPadOS)".to_owned(),
                platform: "ios".to_owned(),
            },
            DiscoveredHeadlessController {
                name: "Pixel 9".to_owned(),
                platform: "android".to_owned(),
            },
        ];
        let (merged, added) = merge_discovered_controllers(&existing, &discovered);
        assert_eq!(added, 1);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].width, 2752);
        assert_eq!(merged[1].width, 0);
    }

    #[test]
    fn parses_audit_detail_with_spaces() {
        let parsed = parse_controller_from_audit_detail(
            "client=My iPad Air (iPadOS) platform=ios peer=192.168.1.5:5000 relay=false",
        )
        .unwrap();
        assert_eq!(parsed.name, "My iPad Air");
        assert_eq!(parsed.platform, "ios");
    }

    #[test]
    fn resolves_last_connected_matching_rule_from_ordered_sessions() {
        let rules = vec![
            mk_rule("iPad Air", 2360, 1640, true, true),
            mk_rule("mbp14", 3130, 1964, true, true),
            mk_rule("Web", 0, 0, true, true),
            mk_rule("Old", 1920, 1080, false, false),
        ];
        let mut sessions = vec![("s1", "iPad Air (iPadOS)")];
        assert_eq!(
            resolve_preset_from_sessions(sessions.iter().copied(), &rules)
                .unwrap()
                .rule_name,
            "iPad Air"
        );

        // Unconfigured / disabled controllers do not override the active preset.
        sessions.push(("s2", "Web"));
        sessions.push(("s3", "Old"));
        assert_eq!(
            resolve_preset_from_sessions(sessions.iter().copied(), &rules)
                .unwrap()
                .rule_name,
            "iPad Air"
        );

        // Second matching controller wins.
        sessions.push(("s4", "mbp14 (macOS)"));
        let cur = resolve_preset_from_sessions(sessions.iter().copied(), &rules).unwrap();
        assert_eq!(cur.rule_name, "mbp14");
        assert_eq!((cur.width, cur.height, cur.hi_dpi), (3130, 1964, true));

        // Removing s4 falls back to s1.
        sessions.retain(|(sid, _)| *sid != "s4");
        assert_eq!(
            resolve_preset_from_sessions(sessions.iter().copied(), &rules)
                .unwrap()
                .rule_name,
            "iPad Air"
        );

        sessions.retain(|(sid, _)| *sid != "s1");
        assert!(resolve_preset_from_sessions(sessions.iter().copied(), &rules).is_none());
    }
}
