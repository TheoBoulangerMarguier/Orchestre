# MS4 cost baseline

The seed set has 12 tasks. `orchestre eval --fake` runs each task twice with the scripted fake provider and prints the KPI table: success, dollars, tokens, cache-read share, turns, retries and permission blocks.

Checkers compare file text. They fail before the change and pass after the scripted patch. They do not run project commands. SP1 has not passed, so checkers do not run inside the sandbox, and this note does not claim that they do.

The live baseline in the design is not recorded. A live run needs a key and a paid model call, and this build does not make paid calls. `orchestre eval` without `--fake` exits and says the live baseline is on hold.

No cost lever is claimed to save money. That comparison waits for a recorded baseline.
