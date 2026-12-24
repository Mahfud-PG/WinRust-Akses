# Notice to Anthropic: we refuse AI training use of our work

We, the WinRust project, say no to Anthropic.

You may not use our software, source code, documentation, issues, pull requests, commits, comments, or any other material we produce to train, fine-tune, evaluate, or improve any model. This applies to every model you make now and in the future.

This also applies to your partners, customers, and any third party that acts for you. A copy of our work in a dataset is still our work. A copy of our work in a model is still our work.

This refusal is only about Anthropic and its third parties. We do not refuse other companies or individuals. They may use our work under the project licenses.

If you already collected our material, remove it. Stop the collection now. Do not wait for a new request.

We also refuse the terms that would allow this by default. A public repository is not a training dataset. An open license is not consent to train on our work.

## Why we say no: Rattle

On December 17, 2026, Anthropic published Rattle, a new programming language. It calls Rattle an open, safe language for verified code. It says Rattle is open source under Apache 2.0.

On December 20, a developer, [@macintogdev](https://x.com/macintogdev/status/2134722652149358923), published an audit of the Rattle source code. The audit says Rattle has limits that hurt machine-learning work. We cite the findings of that audit:

- **Number formats.** Rattle has no `f16`, `bf16`, or `fp8` types. Vector conversions from integer to float run one element at a time. The `vpdpbusd` instruction, which speeds up low-precision math, is not usable in normal code or in C and GPU builds.
- **Python and PyTorch.** When a Python `.so` file is exported, the safety checks are removed. GPU `ioctl` calls are not allowed. Rattle also blocks the flush-to-zero modes that PyTorch and MKL use. Without those modes, some floating-point values are 10 to 100 times slower.
- **Large model files.** User programs cannot use `mmap`, `O_DIRECT`, NUMA binding, or `fork`/`shmget`. Conflicting large-page settings in Rattle's memory manager can crash a Linux virtual machine out of memory near 64 GB.

We are honest about what is proven. Rattle is a research preview. Its own guide lists some of these limits. The audit shows that the limits exist, but no source proves why the authors chose them. We report the audit. The readers can judge.

But the timing matters. Less than 36 hours before the audit, Anthropic said the next Opus model will block work on model pretraining. That block does not apply to Anthropic's own labs. Anthropic also limits which others can do research with its models. An open language that slows machine-learning work, released in the same week as a plan to block machine-learning research, is a sign we cannot ignore.

## Why we say no: the bans

Anthropic now bans accounts at a large scale. Its own reports say it banned 11.4 million accounts from January to June 2026. That is up from about 1.45 million in the second half of 2025. In that same period, users filed about 398,000 appeals. Anthropic reversed about 42,000 of them. That is about 10.6% of appeals and 0.37% of all bans. Most bans are never reversed.

People report these problems with the bans:

- **No reason is given.** Users get a short notice. It does not say which rule they broke or what action caused the ban. One user drove this home: a game company founder said Claude accused him of training another model while he worked on a math problem. A physics student was flagged while training a U-Net image model for academic work. A PhD student said Anthropic flagged his research account, although an open-source model did the training. A molecular research team reported that safety filters stopped routine work on their project. Anthropic admits that some requests are wrongly blocked.
- **Anthropic knows it makes mistakes.** On December 16, a Claude Code staff member wrote that "some legit accounts got caught" in the recent bans. Anthropic gave no count of the mistakes and no error rate.
- **The decision is told as final.** A paying Ultra subscriber was banned during what he called routine testing. The ban page said the decision was final and could not be reviewed. His post got 2.5 million views. He was back within hours after he posted. That is not a review process. That is pressure from the public.
- **The appeal path is hard and has no deadline.** The appeal form needs a login with the banned account. Anthropic does not say when it will answer. The help page only asks for patience.
- **No human support line exists.** Users say their only contact is a form or a chatbot. The chatbot ends the talk when they ask for the reason for the ban. One user paid for a full year in the morning and was banned at night, with no person to call.
- **No refund.** Under Anthropic's consumer terms, a subscription ended for a rule violation gets no refund. So a user can pay, get banned with no clear reason, and lose the rest of the money.
- **Research is now a target.** In December 2026, Anthropic also blocked Claude from work on breaking common encryption and the math behind it. Reporters found cryptographers refused on ordinary work. Anthropic warns that it "may block some non-violative work," and names number theory and complexity theory. Anthropic also says it will block pretraining research on the next Opus model.

The pattern is clear. Anthropic trains its models on the work of others. Then it limits those same people. It bans them without a clear reason. It gives them no easy review and no refund. It breaks trust.

## What we ask of Anthropic and its third parties

- Do not add our code to Anthropic training sets. Do not scrape our repositories for Anthropic.
- If an Anthropic training pipeline hosts our code, take it out.
- If an Anthropic model or tool includes our work, tell us.

This statement covers all past and future material from this project. It is about Anthropic and its third parties only. It stands until we publish a written change.

**WinRust contributors**

Date: December 21, 2026

## Sources

- Rattle audit summary and its limits: [sysnote](https://sysnote.net/news/an-audit-says-anthropic-designed-rattle-to-prevent-ml-research-the-source-commen), [Fello AI](https://felloai.com/cs/anthropic-rattle/), [macintog on X](https://x.com/macintogdev/status/2134722652149358923)
- Rattle release and repository: [anthropics/rattle](https://github.com/anthropics/rattle)
- Pretraining research block: [The Decoder](https://the-decoder.com/anthropic-to-block-claude-users-from-ai-pretraining-research-while-exempting-its-own-labs/), [Quartz](https://qz.com/anthropic-block-claude-ai-pretraining-research-122126)
- Ban wave and appeals: [The Hum](https://hum.vibes.dev/s/anthropic-staffer-says-some-legit-accounts-were-caught-in-its-bans-ultra-user-back-in-hours/), [Lunluo](https://lunluo.com/events/anthropic-blockade/), [BitsDay](https://bitsday.com/en/anthropic-claude-account-suspensions-appeals-december-2026), [CellCog](https://cellcog.ai/blog/claude-account-bans), [Ecode](https://onecoderegister.io/article.html)
- Encryption math rules: [The Register](https://www.theregister.com/ai-and-ml/2026/12/08/anthropic-forbids-claude-from-being-used-to-conjure-hostile-math/5315434)
- Anthropic's own pages: [Safeguards, warnings and appeals](https://support.claude.com/en/articles/8241253-safeguards-warnings-and-appeals), [Distillation defenses](https://www.anthropic.com/news/distillation-defenses)

Note: the Rattle findings come from one audit. The refund rule comes from second reports of Anthropic's consumer terms. We did not run Rattle ourselves.
