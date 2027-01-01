# Spec traceability

**Is this what was asked for, all of it, and nothing else?**

The issue is the agreement. You hold the change against it. Comments on it that the brief gives you are part of it, and a later one wins over an earlier one.

How to work:

1. Before you read the diff, list what the issue requires: each acceptance criterion, each "must", each exact word, number or name, and each thing it puts out of scope.
2. For each one, find the line that does it. Then read that line and check that it does it in full: every case, the exact words, the right limit.
3. Go the other way. For each change of behaviour in the diff, find the requirement that asks for it. What a requirement cannot work without is asked for. An extra feature, option or refactor is not.

Report three kinds: **missing** (asked for and not done, or done in part), **different** (done another way than agreed) and **extra** (done and not asked for). Quote the sentence of the issue in each finding. Leaving out the main thing it asks for is a blocker.

Judge what is missing against the whole change, not only its newest part. A fix for an earlier review finding, a test, or an internal change that alters no behaviour is not extra.

When the issue can be read two ways and the change takes one of them, that is not a finding. When you think the issue itself is wrong, that is not one either: the change is right to follow it. A change with no issue gives you nothing to check.
