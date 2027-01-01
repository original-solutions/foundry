# Reliability

**What happens when this stops half-way, runs twice, or meets ten times the load?**

How to work:

1. Find each step that can fail or hang: a network call, a file write, a lock, a child process, a database write. For each, follow what the code does when it fails, and what the person sees.
2. Stop the program in your head between each pair of steps that change something. What is left behind? Does the next start repair it, repeat it, or get stuck on it?
3. Run it twice at once, and once again after it has finished. Look for a check and an act with a gap between them, and for an action that must happen once and can happen twice.
4. Look for what grows with no limit: a list read whole, a query inside a loop, a retry with no end or no pause, a file nothing deletes, a wait with no timeout.
5. Ask whether anyone would know. An error that is swallowed, or logged without saying what it was about, hides the next failure.

Each finding names the moment of failure, the state it leaves, and who or what has to put it right. Only report load that the product could plausibly meet, and say what number you have in mind.
