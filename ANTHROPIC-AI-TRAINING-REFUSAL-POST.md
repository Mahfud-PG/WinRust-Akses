# Short post

**WinRust says no to Anthropic.**

We refuse to let Anthropic train on WinRust or on anything we produce: code, docs, issues, pull requests, comments. This also covers Anthropic's partners and third parties. This refusal is only about Anthropic and its third parties. Other companies and individuals are not covered. A public repository is not an Anthropic training dataset. An open license is not consent for Anthropic.

Why we say no:

- Anthropic's new "safe, open" language Rattle has limits that hurt machine-learning work. An audit found no `f16`, `bf16` or `fp8`, broken Python and PyTorch paths, and no `mmap` for model files. In the same week, Anthropic said the next Opus model will block pretraining research for everyone but its own labs.
- Anthropic bans paying users without a clear reason. Staff admit "some legit accounts got caught." The ban page says the decision is final. There is no human support line. There is no refund. People doing math and academic research get flagged too.

Anthropic trains on the work of others, then limits those same people. Trust is broken.

Read the full statement, with sources: [ANTHROPIC-AI-TRAINING-REFUSAL.md](ANTHROPIC-AI-TRAINING-REFUSAL.md).

Anthropic and its third parties: do not add our code to your training sets. If you already did, remove it.
