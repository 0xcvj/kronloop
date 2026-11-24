# Memory test questions for release-assistant. Lines starting with # are ignored.
# A file with one good block, a bad category, a good block after it,
# a block set to keep: no, and a block with an unknown key.

## Q1
category: update
lang: en
question: Is "in-app chat only" still the plan?
answer: No. Telegram is the first chat channel since 2026-11-17.
must_contain: Telegram; 2026-11-17
sources: dec-telegram-first-3c1a
keep: yes

## Q2
lang: en
question: What is the chat channel?
answer: Telegram.
category: chit_chat
sources: dec-telegram-first-3c1a
keep: yes

## Q3
category: abstention
lang: en
question: Which database does the Quokka gateway use?
answer: I don't know.
sources:
keep: yes

## Q4
category: single_fact
lang: en
question: How long does CI take on macOS?
answer: About 40 minutes.
sources: fct-ci-timing-0b22
keep: no

## Q5
category: single_fact
lang: en
colour: blue
question: How long does CI take on macOS?
answer: About 40 minutes.
sources: fct-ci-timing-0b22
