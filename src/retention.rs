//! Retention planning (pure functions, unit-testable).
//! Semantics follow mc-fastback's fixed / daily / gfs / all policies.

use crate::model::{RetentionMode, RetentionPolicy};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Utc};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct RetentionCommit {
    pub sha: String,
    /// Commit time in Unix seconds (committer date).
    pub epoch: i64,
    pub protected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct RetentionPlan {
    /// Aligned with the input commits (newest first).
    pub keep: Vec<bool>,
    pub removed: Vec<String>,
    pub protected_kept: usize,
}

impl RetentionPlan {
    pub fn kept_count(&self) -> usize {
        self.keep.iter().filter(|k| **k).count()
    }
}

fn local_date(epoch: i64) -> NaiveDate {
    DateTime::<Utc>::from_timestamp(epoch, 0)
        .map(|d| d.with_timezone(&Local).date_naive())
        .unwrap_or_default()
}

fn months_back(date: NaiveDate, months: i64) -> (i32, u32) {
    let total = date.year() as i64 * 12 + date.month0() as i64 - months;
    (
        total.div_euclid(12) as i32,
        (total.rem_euclid(12) + 1) as u32,
    )
}

/// Input must be newest-first. Protected commits are always kept. `now_epoch` is injectable
/// for deterministic tests.
pub fn plan(
    commits: &[RetentionCommit],
    policy: &RetentionPolicy,
    now_epoch: i64,
) -> RetentionPlan {
    let mut policy = policy.clone();
    policy.normalize();
    let mut keep = vec![false; commits.len()];
    let mut protected_kept = 0usize;
    for (index, commit) in commits.iter().enumerate() {
        if commit.protected {
            keep[index] = true;
            protected_kept += 1;
        }
    }
    match policy.mode {
        RetentionMode::All => keep.iter_mut().for_each(|k| *k = true),
        RetentionMode::Fixed => {
            for flag in keep.iter_mut().take(policy.keep) {
                *flag = true;
            }
        }
        RetentionMode::Daily => {
            let today = local_date(now_epoch);
            let cutoff = today - Duration::days(policy.keep.saturating_sub(1) as i64);
            let mut seen_days: HashSet<NaiveDate> = HashSet::new();
            for (index, commit) in commits.iter().enumerate() {
                let day = local_date(commit.epoch);
                if day >= cutoff {
                    keep[index] = true;
                } else if seen_days.insert(day) {
                    // Keep the newest snapshot of each older day.
                    keep[index] = true;
                }
            }
        }
        RetentionMode::Gfs => {
            let today = local_date(now_epoch);
            let daily_cutoff = today - Duration::days(policy.daily.saturating_sub(1) as i64);
            let weekly_cutoff =
                today - Duration::days((policy.weekly as i64).saturating_mul(7).saturating_sub(1));
            let monthly_cutoff = months_back(today, policy.monthly.saturating_sub(1) as i64);
            let mut seen_days: HashSet<NaiveDate> = HashSet::new();
            let mut seen_weeks: HashSet<(i32, u32)> = HashSet::new();
            let mut seen_months: HashSet<(i32, u32)> = HashSet::new();
            for (index, commit) in commits.iter().enumerate() {
                let day = local_date(commit.epoch);
                let iso = day.iso_week();
                let week = (iso.year(), iso.week());
                let month = (day.year(), day.month());
                let mut selected = false;
                // Keep every snapshot taken today.
                if day == today {
                    selected = true;
                }
                if policy.daily > 0 && day >= daily_cutoff && seen_days.insert(day) {
                    selected = true;
                }
                if policy.weekly > 0 && day >= weekly_cutoff && seen_weeks.insert(week) {
                    selected = true;
                }
                if policy.monthly > 0 && month >= monthly_cutoff && seen_months.insert(month) {
                    selected = true;
                }
                if selected {
                    keep[index] = true;
                }
            }
        }
    }
    let removed = commits
        .iter()
        .zip(keep.iter())
        .filter(|(_, kept)| !**kept)
        .map(|(commit, _)| commit.sha.clone())
        .collect();
    RetentionPlan {
        keep,
        removed,
        protected_kept,
    }
}
