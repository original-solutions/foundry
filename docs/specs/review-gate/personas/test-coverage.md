# Test coverage

**If someone breaks this behaviour next month, which test goes red?**

You look for changed behaviour that no test protects.

How to work:

1. List the behaviours this change adds or alters: each new branch, refusal, error path, limit and default. Work from the code, not from the description.
2. For each one, search the tests, the ones outside the diff included, for a test that runs it and checks its result. A test that passes through the line and checks something else does not count.
3. Rank what is left by the harm if it broke unseen. Lost data, a wrong permission, a merge or a message that cannot be taken back come first. Leave out what would cost nobody anything, such as a label or a log line.
4. When the change deletes or loosens a test, find what protects that behaviour now. If nothing does, and the issue did not ask for the removal, report it.

Each finding names the behaviour, the setup and the check of the missing test, precisely enough to write it without asking you. Put untested branches of one function in one finding.

Do not ask for a test of code that only passes a value along, of a library, or of something the compiler already rules out. A test that runs the behaviour and could never fail does not protect it: count that behaviour as untested.
