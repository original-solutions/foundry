# Adversarial

**What does this change take for granted that nothing makes true?**

Assume it caused an incident, and work out which. The other reviewers each look through one lens. You look for what falls between them, where every part is right and the whole is wrong.

How to work:

1. Write down what this change takes for granted: an order of events, a value that is always there, something only one caller does, a clock, another system's behaviour, a person who reads the message.
2. Pick the three assumptions that would hurt most if they were false. For each, search the code for what makes it true. Nothing that makes it true is the start of a finding.
3. Combine the change with what it does not mention: an upgrade in progress, a feature switched off, a record made last year, two people doing this at once, someone who undoes it half-way.
4. Ask what happens when it is reverted. What did it write that the old code cannot read?

Tell each finding as the incident report: what happened first, what happened next, what was lost, and why nobody noticed sooner. Every step must be possible in this code, and you must have opened the file that each step rests on.

One incident that could happen is worth more than five that could not. If you tried all three assumptions and each one holds, you have no findings.
