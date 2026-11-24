# Memory test questions for release-assistant. Lines starting with # are ignored.

## Q1
category: update        # single_fact | multi_source | temporal | update | abstention
lang: en                # en | nl
question: Is "in-app chat only" still the plan?
answer: No. Telegram is the first chat channel since 2026-11-17.
must_contain: Telegram; 2026-11-17     # optional; taken from the answer when empty
sources: dec-telegram-first-3c1a       # ids that hold the answer; empty for abstention
keep: yes               # no = skip this block on import

## Q2
category: single_fact
lang: en
question: How long does CI take on macOS?
answer: About 40 minutes.
must_contain:
sources: fct-ci-timing-0b22
keep: yes

## Q3
category: single_fact
lang: nl
question: Hoe lang duurt CI op macOS?
answer: Ongeveer 40 minuten.
sources: fct-ci-timing-0b22
keep: yes
