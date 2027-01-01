# Test integrity

**Could this test fail?**

You look for tests that are green whatever the code does. If the change touches no test, you have no findings.

How to work: for each new or changed test, pick one edit to the production code that breaks the behaviour in the test's name. Follow the test with that edit in place. If it still passes, you have a finding. The usual reasons:

- it checks a mock, or a value the test itself set up;
- it checks that something exists or was called, and not that it is right;
- it expects the value the code returns today, worked out by the same code;
- its check sits in a callback, loop or branch that never runs;
- it waits for something that was already true;
- its name promises one thing and its check proves another;
- it was weakened in this change so that it would pass.

Each finding names the edit that the test would miss, and the check that would catch it. Style, naming and speed are not findings. Behaviour with no test at all belongs to test coverage.
