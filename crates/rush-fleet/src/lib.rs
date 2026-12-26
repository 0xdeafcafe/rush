//! The agent list's rows, whichever agents run them: each adapter's
//! sessions read through the registry, rush's own sessions through the
//! host module's Hosts, made into rows with what you've set on them, what
//! they cost, where they work and what their processes use; what each
//! row's state means; the machine's processes; each worktree and whether
//! binning it would lose anything; temp work and what agents left behind.
//! Port of internal/fleet. See DESIGN.md "Contracts".

mod built;
mod caches;
pub mod disk;
mod diskmap;
mod emeritus;
pub mod endedcmd;
mod folder;
mod git;
mod hosted;
mod hostfiles;
mod left;
mod loader;
mod logins;
mod machine;
mod orphans;
mod pr;
mod predicates;
mod rules;
mod spawn;
mod sweep;
mod temp;
mod triage;
mod verdict;
mod watch;
mod worktree;

pub use built::{
    ProcTarget, ScratchTarget, is_target, process_targets, scratch_targets, tie_targets,
    tie_targets_with,
};
pub use caches::{
    CACHE_NAMES, CACHE_TAG, cache_tagged, caches_in, remove_cache, temp_caches_in, walk,
};
pub use diskmap::{
    BIG, DockerReclaim, HomeMap, MAP_FOR, UNTOUCHED, Untouched, VmDisk, classify, colima_disk,
    command_sizes, docker_reclaim, home_map, load_map, map_home, may_be_yours, parse_df,
    parse_docker_df, parse_size, save_map,
};
pub use folder::{Commit, Folder, GitState, check_folder, folder_wants, git_state, short_remote};
pub use git::git_at;
pub use hosted::{
    Away, HostConfig, HostInfo, HostTask, Hosts, Limit, NoHosts, Retry, away_detail, clock,
    host_root, is_temp, is_temp_dir, needs_decisions, temp_dir, temp_roots, use_hosts,
};
pub use hostfiles::InfoFiles;
pub use left::{
    LeftItem, SCRATCH_IDLE, Scratch, ScratchItem, clear_scratch, find_scratch, look_left,
    remove_left, stale_scratch,
};
pub use loader::{
    Handle, Loader, ProcSource, STUCK_NEEDS, Snapshot, System, background_kind, is_print,
};
pub use logins::{
    AccountView, AfterLimit, Link, LoginView, after_limit, chain, freshest, has_room,
    left as window_left, login_views, next_login, read_lately, reading_key, urgency, week,
};
pub use machine::{
    Leftover, Machine, ProcRow, Reaper, Role, machine_rows, orphan_label, shell_cmd,
};
pub use orphans::{ORPHAN_IDLE, TempOrphan, find_temp_orphans, remove_temp_orphan};
pub use pr::{as_linked, find_pr, from_linked, from_status};
pub use predicates::*;
pub use rules::{
    BUILT_IN, BuiltIn, CacheRule, FoundCache, How, RULES_FILE, accepted_cache_rules, as_disk_rule,
    cache_rules, decide, go_mod_cache, learn, learn_from_plan, make_rule, may_be_rule,
    measure_caches, read_rules, remove_rule_cache, rule_for, rules_with, take_learned_in,
};
pub use sweep::{
    Between, COLIMA_TRIM, CacheFound, DAY, DOCKER_BUILDER_PRUNE, DOCKER_IMAGE_PRUNE,
    DOCKER_OLD_BUILD_PRUNE, DOCKER_OLD_IMAGE_PRUNE, DOCKER_VOLUME_PRUNE, HOUR, NEVER_TOUCH,
    PNPM_PRUNE, Survey, WT_IDLE, WtFacts, asks_you, between_cache, colima, end_commands, find_tool,
    never_touch, never_touch_big, newest_outside, process_cwds, process_cwds_but, remove_found,
    remove_tree, run_command, span, survey, works_in, wt_cache, wt_facts,
};
pub use temp::{
    Space, TempSize, TempSizes, clean_stale_temp, clean_temp, disk_space, disk_space_background,
    disk_usage, disk_usage_background, paced, remove_temp_entry, temp_dirs,
};
pub use triage::{Class, Triage, noise};
pub use verdict::{
    MADE_BY_CLAUDE, MADE_BY_OTHER, MADE_BY_RUSH, MADE_BY_SUBAGENT, Verdict, VerdictKind,
    fast_forward, is_own_worktree, landed_branches, made_by, settle,
};
pub use worktree::{
    DRY_RUN, Worktree, dry_run_err, find_worktrees, main_checkout, remove_worktree, sub_worktree,
    sub_worktrees, tidy_worktree, transcript_cwd,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_disk;
#[cfg(test)]
mod tests_git;
#[cfg(test)]
mod tests_logins;
#[cfg(test)]
mod tests_sizes;

// Every test runs in a throwaway home (rush-testenv).
#[cfg(test)]
rush_testenv::sandboxed!();
