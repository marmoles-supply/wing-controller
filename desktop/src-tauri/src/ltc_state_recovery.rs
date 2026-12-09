//! Conservative state projection for a forward-only recovery of an armed show.

use super::timecode::{CueRepeat, RecoveryCue, TimecodePosition};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

/// Lift a cyclic clock reading to the unique positive advance near the independent clock.
pub(crate) fn resolve_advance(residue: i64, modulus: i64, expected: f64, tolerance: f64) -> Option<i64> {
    // Keep comparisons exact enough to decide the phase and refuse ambiguous windows.
    if !(0.0..=(1_u64 << 52) as f64).contains(&expected)
        || !(0.0..modulus as f64 / 2.0).contains(&tolerance)
    {
        return None;
    }
    let turns = ((expected - residue as f64) / modulus as f64).round() as i64;
    let advance = turns.checked_mul(modulus)?.checked_add(residue)?;
    (advance > 0 && (advance as f64 - expected).abs() <= tolerance).then_some(advance)
}

/// Use monotonic time to lift an LTC reading, which repeats after one SMPTE day.
pub(crate) fn elapsed_frames(
    before: TimecodePosition,
    now: TimecodePosition,
    elapsed: Duration,
    fps: f32,
) -> Option<i64> {
    if before.rate != now.rate || before.drop_frame != now.drop_frame || elapsed.is_zero() {
        return None;
    }
    let day = TimecodePosition::frames_in_a_day(before.rate, before.drop_frame);
    let residue = (now.to_frames() - before.to_frames()).rem_euclid(day);
    resolve_advance(residue, day, elapsed.as_secs_f64() * f64::from(fps), 2.0)
}

pub(crate) type MuteState = BTreeMap<String, i32>;
pub(crate) type RecoveryMacros = HashMap<String, RecoveryMacro>;

pub(crate) struct RecoveryMacro {
    pub(crate) mutes: Option<MuteState>,
    pub(crate) addresses: Option<Vec<String>>,
}

/// Maillot WING OSC Remote Protocol, appendix parameters e.g. /bus/1/mute (I, 0..1).
/// Only documented channel/bus mutes are admitted. A mixed macro is ineligible as a unit.
pub(crate) fn mute_address(address: &str) -> bool {
    let Some((bank, rest)) = address.strip_prefix('/').and_then(|path| path.split_once('/')) else {
        return false;
    };
    let Some(id) = rest.strip_suffix("/mute").and_then(|id| id.parse::<u8>().ok()) else {
        return false;
    };
    match bank {
        "ch" => (1..=40).contains(&id),
        "bus" => (1..=16).contains(&id),
        _ => false,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RecoveryPlan {
    pub(crate) mutes: MuteState,
    pub(crate) skipped: Vec<String>,
}

pub(crate) fn fold_cues(ordered: &[RecoveryCue], macros: &RecoveryMacros) -> RecoveryPlan {
    let mut plan = RecoveryPlan::default();
    for row in ordered {
        let cue = &row.cue;
        let effect = cue.macro_id.as_ref().and_then(|id| macros.get(id));
        if let Some(mutes) = effect.and_then(|macro_effect| macro_effect.mutes.as_ref())
            .filter(|_| row.needs_repair && cue.repeat_policy() == CueRepeat::Pass)
        {
            plan.mutes.extend(mutes.iter().map(|(path, value)| (path.clone(), *value)));
            continue;
        }
        if cue.macro_id.is_none() && cue.macro_index.is_none() { continue; }
        // A later confirmed or omitted effect can supersede an earlier mute. Never apply
        // the earlier value when the later effect could also touch the same destination.
        if let Some(addresses) = effect.and_then(|macro_effect| macro_effect.addresses.as_ref()) {
            for path in addresses { plan.mutes.remove(path); }
        } else {
            plan.mutes.clear();
        }
        if row.needs_repair { plan.skipped.push(cue.at.describe()); }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use super::super::timecode::TimecodeCue;

    fn cue(id: &str, seconds: u8, repeat: &str) -> TimecodeCue {
        serde_json::from_value(json!({
            "id": id, "macro_id": id, "repeat": repeat, "enabled": true,
            "at": {"hours":0,"minutes":0,"seconds":seconds,"frames":0,"rate":"fps30","drop_frame":false}
        })).unwrap()
    }

    #[test]
    fn folds_only_absolute_pass_mutes_and_skips_a_missed_start() {
        let on = cue("on", 10, "pass");
        let off = cue("off", 11, "pass");
        let start = cue("start", 1, "show");
        let mixed = cue("mixed", 12, "pass");
        let state = |value| RecoveryMacro {
            mutes: Some(BTreeMap::from([("/bus/1/mute".into(), value)])),
            addresses: Some(vec!["/bus/1/mute".into()]),
        };
        let macros = HashMap::from([
            ("on".into(), state(1)), ("off".into(), state(0)),
            ("start".into(), state(1)), ("mixed".into(), RecoveryMacro {
                mutes: None, addresses: Some(vec!["/bus/9/preins/on".into()]),
            }),
        ]);
        let rows: Vec<_> = [start, on.clone(), off.clone(), mixed].into_iter()
            .map(|cue| RecoveryCue { cue, needs_repair: true }).collect();
        let plan = fold_cues(&rows, &macros);
        assert_eq!(plan.mutes, state(0).mutes.unwrap());
        let only_on = fold_cues(&[RecoveryCue { cue: on.clone(), needs_repair: true }], &macros);
        assert_eq!(only_on.mutes, state(1).mutes.unwrap());
        let later_confirmed = fold_cues(&[
            RecoveryCue { cue: on, needs_repair: true }, RecoveryCue { cue: off, needs_repair: false },
        ], &macros);
        assert!(later_confirmed.mutes.is_empty());
        assert_eq!(plan.skipped, ["00:00:01:00", "00:00:12:00"]);
    }

    #[test]
    fn elapsed_phase_accepts_long_outages_and_a_day_wrap_but_refuses_a_seek() {
        let before = TimecodePosition::from_frames(6243, super::super::timecode::TimecodeRate::Fps30, false);
        let after = TimecodePosition::from_frames(6721, before.rate, false);
        assert_eq!(elapsed_frames(before, after, Duration::from_millis(15919), 30.0), Some(478));
        assert_eq!(elapsed_frames(after, before, Duration::from_millis(15919), 30.0), None);
        assert_eq!(elapsed_frames(before, after, Duration::from_millis(16919), 30.0), None);
        for seconds in [31_i64, 90, 300, 86_400, 86_490] {
            let advance = seconds * 30;
            let next = TimecodePosition::from_frames(before.to_frames() + advance, before.rate, false);
            assert_eq!(elapsed_frames(before, next, Duration::from_secs(seconds as u64), 30.0), Some(advance));
        }
    }
}
