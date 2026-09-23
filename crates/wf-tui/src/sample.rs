//! A hardcoded tree, for the tests. The app itself shows the daemon's since
//! M3.5; this stays because a test about folding or rollup should not need a
//! daemon to have something to fold.
//!
//! It is shaped to exercise the cases that are easy to get wrong rather than to
//! look tidy: a project whose sessions sit in worktrees, a project with no
//! worktree level at all (the plain-working-directory case), every status in the
//! table, and enough rows to force the pane to scroll on a short terminal.

use crate::harness as status;
use crate::model::tree::{Tree, TreeBuilder};

pub fn tree() -> Tree {
    let mut b = TreeBuilder::new();

    let workflow = b.project("workflow");
    let tree_widget = b.worktree(workflow, "feat/tree-widget");
    b.session(tree_widget, "m3.1 the tree", status::NEEDS_FEEDBACK);
    b.session(tree_widget, "rollup ranks", status::FINISHED_UNREAD);
    let palette = b.worktree(workflow, "feat/palette");
    b.session(palette, "light theme", status::RUNNING);
    let main = b.worktree(workflow, "main");
    b.session(main, "plan review", status::FINISHED);
    b.session(main, "toolchain notes", status::TERMINATED);

    // No worktree level: these sessions run in the project's own checkout.
    let titan = b.project("titan-time");
    b.session(titan, "TT-671 approvals", status::RUNNING);
    b.session(titan, "TT-702 exports", status::FRESH);
    b.session(titan, "TT-688 timesheet", status::DISCONNECTED);

    let nebula = b.project("nebula (reference)");
    let read_only = b.worktree(nebula, "main");
    b.session(read_only, "read the event loop", status::TERMINATED);
    b.session(read_only, "pacing notes", status::FINISHED);

    b.build()
}
