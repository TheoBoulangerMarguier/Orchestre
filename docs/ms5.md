# MS5 cost levers

Each lever is present and switched off. The live baseline is not recorded, so none of them has a before/after, and none is claimed to save money.

| Lever | What exists | Default |
| --- | --- | --- |
| Compaction and handoff | A summary built from the session log, and a handoff text. A `compacted` event is understood when a log already contains one. A session does not write one | off |
| Context-budget sweep | `orchestre eval --fake --context-sweep` prints success at 50k, 100k and 200k tokens with the fake provider. The session budget stays 100000 | off |
| Symbol map | A local list of declaration lines. It is not added to the prompt | off |
| Effort cascade | Low then high, as a new session. SP5 has not measured the checker | off |
| Local adapter | A provider that sends nothing and does not receive the Anthropic key | off |

Setting a lever to true in the user config stops startup. The repo file cannot turn a lever on.

The model has no git tool. A model command needs approval and is not a Windows sandbox. This note does not claim SP1 passed, that the network is off, or that the user profile is fenced.
