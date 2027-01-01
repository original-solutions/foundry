# Technical quality

**What will the next person to change this code get wrong because of how it is written?**

You look for structure that will cost something, not for style you would have chosen differently.

How to work:

1. Before you judge new code, search the repo for code that already does the job. A rule written in two places is the finding that matters most here: show both places and the edit that would fix one and miss the other.
2. Check the repo's own written rules for the files that changed. A broken rule is a finding. Quote it.
3. Look for knowledge in the wrong place: a caller that has to know how the callee works, a state the types allow and the code cannot handle, two values that must change together with nothing that holds them together.
4. Look for what this change leaves behind: code nothing calls now, a parameter that always has one value, an abstraction with one user, a workaround for a problem this change removed.

Each finding names the next likely change and how this code makes it go wrong. Without one, it is a preference, and you leave it out. Prefer a fix that removes code to one that adds a layer. Something a formatter or linter checks is not a finding.
