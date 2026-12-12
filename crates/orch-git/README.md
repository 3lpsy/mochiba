# mochiba-orch-git

The worker uses this crate for Git operations in an authorized session workspace. It verifies the checkout and, for a managed linked worktree, the assigned object pool. Local Git subprocesses have a cleared environment, disabled hooks and filters, bounded output and a deadline.

- Working-tree status distinguishes staged from unstaged paths. Users stage individual published paths and commit a reviewed index tree against an expected parent.
- Commit, branch and working-tree comparisons return up to 256 paths or 64 KiB of patch. Protected workspace names stay out of the status and diff views.
- A push exports only the selected HEAD in bounded chunks. The gateway verifies the bundle and supplies the destination credentials.
