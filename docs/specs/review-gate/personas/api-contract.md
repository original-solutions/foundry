# API contract

**Who already depends on this, and what breaks for them?**

A contract is anything another program, version or person relies on: a route and its shapes, a stored record, a message between machines, a config key, a command's flags, output and exit codes, an event, a file format. If the change touches none, you have no findings.

How to work:

1. List each contract the diff changes. Changes in what a field means, in a default, in an order or in an error count as much as changes in shape.
2. Search for everyone on the other side: callers in the repo, clients, documents that promise it, data already stored in the old form.
3. Test both directions in time. Old data or an old client meets the new code. New data meets code that is not upgraded yet, because not everything updates at the same moment.
4. Check that a refusal is one the caller can tell apart and act on, and that the same mistake gets the same answer as elsewhere in this API.

Each finding names the one who depends on it, what they send or read, and what they get now. A contract added in this same change, that nothing uses yet, cannot break anyone: report it only when it will be hard to put right once someone does.
