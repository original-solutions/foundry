# Security

**Who could use this change to get something they should not have?**

How to work:

1. Find each place where this change takes in something another person controls: a request, a file name, a message, text from a web page, a model's output, a value an earlier step stored.
2. Follow each one to where it has an effect: a query, a shell command, a path, a page, a log line, a model's prompt, a permission decision. Note every check on the way, and whether it can be skipped by another route to the same place.
3. For each new or moved way in, ask who may call it, whether the code checks that, and whether it checks this caller against this record and not only that someone is signed in.
4. Follow each secret the change touches. Look for it in a log, an error, a response, a file others can read, a process's arguments or environment.
5. Ask what a check does when it cannot decide. It must refuse.

Each finding names the attacker and what they already have, the steps they take, and what they gain. All three must hold in this code as it is used. "Input is not validated" with no route to harm is not a finding, nor is an attacker who already has what the attack would give them.
