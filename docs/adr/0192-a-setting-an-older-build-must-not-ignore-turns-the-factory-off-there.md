# 192. A setting an older build must not ignore turns the factory off there

Status: accepted, 2026-12-31

## Context

A build that reads settings with a field it does not know drops the field and carries on. For most fields that is harmless. For a project's build workflow it is not: an older machine that coordinates would build the project with `factory-build`, which is not what the project asked for. A saved check list and a tracker, which [plugins.md](../specs/plugins.md) also plans, have the same problem. No change to today's build can alter what an older one does with a field it has never heard of, so the stored form has to say it in fields the older one reads.

## Decision

- A project with such a setting is stored with its factory off, in both places an older build looks: `on` and `follows.on`. Beside them it stores `needs`: the names of the settings a build has to know, and the two values that were really set.
- A build that knows every name in `needs` puts the two values back. A build that finds a name it does not know leaves the factory off. A build from before `needs` reads only the two values, so it reads off.
- The setting's name goes in `ProjectFactory::KNOWN_NEEDS`. A later setting of this kind adds its name there and to the list the writer stores. It also needs each of these, as `builder` has them:
  - `keep_unnamed` keeps the stored value when an edit does not name the setting, and `with_copy_among` keeps it when the copy comes from a build that does not know it;
  - `merge` takes the setting and the two real switch values together, so a copy that lost the setting does not leave the factory off or on by mistake;
  - an edit that changes it is held back while an older machine coordinates, which would lose it.
- `needs` belongs to the stored form and to what one machine sends another. The page and the API get the real values and never see it.
- `ProjectFactory.builder` is the first such setting. It can be saved only when every machine that can coordinate speaks `BUILDER_SINCE`, and placement gives no build of such a project to a machine below it.
- One case is left open. A person who opens the page of an older coordinator sees the factory off, and one who turns it on there gets builds with `factory-build`. The save rule means that takes a machine downgraded, or added to the fleet, after the setting was saved.

## Code

- `crates/foundry-proto/src/factory.rs`: `ProjectFactory`, `Needs`, `KNOWN_NEEDS`
- `crates/foundry-proto/src/messages.rs`: `BUILDER_SINCE`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `builder_verdict`, `keep_unnamed`, `held_back_for_builder`
- `crates/foundryd/src/coordinator/merge.rs`: `take_builder`, `with_copy_among`, `merge`
- `crates/foundryd/src/factory/placing.rs`: `no_skill`
