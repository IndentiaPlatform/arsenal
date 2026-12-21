---
section: Fixed
issues: [#27]
---
- **Concurrent writers to one IndentiaDB tenant no longer fail with `40P01 concurrent IndentiaDB update`** (#27). Every write swaps the single registry head, and a statement that lost that swap was retried only four times, immediately, so a second writing process (the importer, another instance) could make ordinary writes fail within milliseconds. A losing statement now waits a short random, growing delay before each retry and keeps retrying for up to ten seconds.
