# CLI: secrets

A user keeps a secret in the machine's own secret store with `foundryd secret set <name>`, clears the stored gateway URL with `foundryd secret clear gateway-url`, and names the machine's default GitHub login with `foundryd github default <login>`.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/secrets.rs

## Sub-features

- **Set a secret**: `foundryd secret set <name>` reads one line from stdin and stores it as `gateway`, `gateway-management`, `gateway-url`, `vims` or `github:<login>`. A `gateway-url` value must be an http or https URL on one line. It prints `foundryd secret set <name>: stored; no restart is needed` and never prints the value. For `gateway-management` the message reads `foundryd secret set gateway-management: stored; a running foundryd checks the gateway with it next, unless it already holds a key the gateway takes`.
- **Clear the gateway URL**: `foundryd secret clear gateway-url` empties the stored `gateway-url` and prints `foundryd secret clear gateway-url: cleared; no restart is needed`. Any other name prints `foundryd secret clear: only gateway-url can be cleared`, clears nothing and exits 1.
- **Set a GitHub App**: `foundryd secret set github-app:<owner>` reads the App ID on the first line and the PEM private key after it. Unreachable here: it needs a real key.
- **Refused name or value**: a name that is not one of those, an empty stdin or a value with a control character stores nothing and exits 1.
- **Default login**: `foundryd github default <login>` stores the login as this machine's default and prints `foundryd github default: <login> is this machine's default login`.
- **Refused login**: an argument that is not letters, digits, `-` and `_` (at most 39 characters) is refused and not echoed.

## How to get to it (user POV)

- `foundryd secret set gateway` and `foundryd secret set gateway-management`, run before the first start (`docs/install.md`, "Before you install"); `foundryd secret set vims` for a Vims host.
- `foundryd secret set github:<login>` and `foundryd github default <login>` when setting up the factory (`docs/install.md`, "Set up the factory").
- The same secrets can be stored from Settings → Machines → the machine's page → `Kept on this machine`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout. The page `/settings/machines/<id>` of `fm-machine` can be opened from Settings → Machines.
- Every command runs through `fd`, defined in the README's `Run the app`. Here its `FOUNDRY_HOME` holds the file store `$DATA/secrets.json`, and its `FOUNDRY_SECRETS=file` keeps every step out of the real macOS keychain.
- `launch.sh` set `gateway` to `sk-fm-not-a-real-key`. `$DATA/secrets.json` holds no `github:fm-cli-secrets-login`. It may already hold a `github-default` from another area: note it first with `python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("github-default"))' "$DATA/secrets.json"` (a login, not a secret) and put it back in Cleanup. Below it is called `PREV`; where `PREV` is none, the Cleanup step cannot restore it.
- `names() { python3 -c 'import json,sys; print(sorted(json.load(open(sys.argv[1]))))' "$DATA/secrets.json"; }` lists the names in the store and never its values. The identity and key-table names show too.

- **Set a secret.** `printf 'fm-not-a-token\n' | fd secret set github:fm-cli-secrets-login; echo "exit=$?"` prints `foundryd secret set github:fm-cli-secrets-login: stored; no restart is needed` and `exit=0`. `names` now lists `github:fm-cli-secrets-login`. `grep -c fm-not-a-token $DATA/secrets.json` is `1` and the command printed no token.
- **Set the gateway key.** `printf 'sk-fm-cli-secrets-gateway\n' | fd secret set gateway` prints `foundryd secret set gateway: stored; no restart is needed`. `python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["gateway"])' "$DATA/secrets.json"` prints `sk-fm-cli-secrets-gateway`.
- **Refused name.** `printf 'x\n' | fd secret set fm-cli-secrets-bad; echo "exit=$?"` prints `foundryd secret set: the name is not a secret to set here; the names are gateway, gateway-management, gateway-url, vims and github:<login>, where a login is letters, digits, - and _, at most 39 characters, and github-app:<owner>, where the owner is a login too` and `exit=1`. The name is not quoted. `names` is unchanged.
- **Refused value.** `fd secret set gateway </dev/null; echo "exit=$?"` prints `foundryd secret set: no value on stdin for gateway` and `exit=1`. The gateway value is still `sk-fm-cli-secrets-gateway`. A value with a control character (`printf 'a\001b\n' | fd secret set gateway`) prints `foundryd secret set: the value holds a control character` and `exit=1`. A value ending `\r\n` (`printf 'sk-fm-crlf\r\n' | fd secret set gateway`) is stored without the `\r` (`exit=0`, the stored value reads `sk-fm-crlf`); a blank line (`printf '\n'`) prints `no value on stdin for gateway` and `exit=1`. Set the gateway back in Cleanup.
- **Set the gateway URL.** `printf 'http://fm-cli-secrets.invalid:8317\n' | fd secret set gateway-url; echo "exit=$?"` prints `foundryd secret set gateway-url: stored; no restart is needed` and `exit=0`. `names` now lists `gateway-url`. A value that is not an http or https URL (`printf 'ftp://x\n' | fd secret set gateway-url`) prints `foundryd secret set: the gateway URL must be an http or https URL with a host, on one line` and `exit=1`, and the stored URL is unchanged. `fd` sets `FOUNDRY_GATEWAY_URL`, which wins over the stored one, so `POST /api/machines/<id>/secrets/clear` with `{"name":"gateway-url"}` answers `409` `the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here` and the stored URL stays. `fd secret clear gateway; echo "exit=$?"` prints `foundryd secret clear: only gateway-url can be cleared` and `exit=1`, and the gateway key is unchanged. `fd secret clear gateway-url; echo "exit=$?"` prints `foundryd secret clear gateway-url: cleared; no restart is needed` and `exit=0`, and `python3 -c 'import json,sys; print(repr(json.load(open(sys.argv[1])).get("gateway-url")))' "$DATA/secrets.json"` prints `''`: an empty value is no URL. `names` still lists `gateway-url`; Cleanup removes the name.
- **Refused App.** `printf 'abc\nnot a key\n' | fd secret set github-app:fm-cli-secrets; echo "exit=$?"` prints `foundryd secret set: the first line on stdin for github-app:fm-cli-secrets is not a GitHub App ID, which is digits only; nothing was stored` and `exit=1`.
- **Default login.** `fd github default fm-cli-secrets-login; echo "exit=$?"` prints `foundryd github default: fm-cli-secrets-login is this machine's default login` and `exit=0`. `names` lists `github-default` (it already did if `PREV` was set), and the stored login now reads `fm-cli-secrets-login`.
- **Refused login.** `fd github default 'not a login!'; echo "exit=$?"` prints `foundryd github default: the argument is not a GitHub login; a login is letters, digits, - and _, at most 39 characters` and `exit=1`. The argument is not echoed, and the stored default is still `fm-cli-secrets-login`.
- **Persistence.** Open Settings → Machines and the page of `fm-machine`; under `Kept on this machine`, heading `GitHub logins` lists `fm-cli-secrets-login` with `default` beside it and no button `Make fm-cli-secrets-login default`. Any other stored login, such as `PREV`, shows a button `Make <login> default` (visible text `Make default`). It may take a few seconds for the machine to report. `Gateway key` reads `Set`.
- **Cleanup.** Restore the gateway key: `printf 'sk-fm-not-a-real-key\n' | fd secret set gateway`. Put the default back: `fd github default <PREV>` (skip if `PREV` was none). The CLI deletes no secret (`secret clear` only empties `gateway-url`) and the machine page has no remove button for a login, so remove the `fm-` token from the store, which is this run's own file: `python3 -c 'import json,os,sys; p=sys.argv[1]; d=json.load(open(p)); [d.pop(k,None) for k in ("github:fm-cli-secrets-login","gateway-url")]; t=p+".fm"; open(t,"w").write(json.dumps(d)); os.chmod(t,0o600); os.replace(t,p)' "$DATA/secrets.json"`. If `PREV` was none, also pop `github-default`. `names` does not list `github:fm-cli-secrets-login` or `gateway-url`, and the machine's page lists only `PREV` (or `None` under `GitHub logins`) once the machine reports again.

## Gotchas

- `FOUNDRY_SECRETS=file` only skips the keychain in a debug build; a release build always uses the keychain on macOS. Run the debug binary from `target/debug`.
- `gateway-management` is deliberately not set here: storing it replaces the fresh app's fleet alert `The gateway cannot be checked: the secret gateway-management is not set` with a different one (the gateway at `gateway.invalid` does not answer), and the CLI cannot unset it. Every other area expects the first text.
- `github-app:<owner>` is unreachable: it needs an App ID and a PKCS#1 RSA private key (`-----BEGIN RSA PRIVATE KEY-----`) that loads. Only its refusal is driven.
- The command takes the value from stdin; with no stdin attached it stops at once with `no value on stdin`. A trailing `\n` or `\r\n` is dropped; a blank value, a line break or a control character is refused.
- `github default` stores the login without checking that a token exists for it. With no token the machine page reads `default, no token held`. It takes effect when a project's factory is turned on with a blank login while this machine is coordinator, which needs GitHub and is not driven.
- `secrets.json` values are plain text in the isolated data dir. Check names, and a value only for a fake key.
- The data store edit in Cleanup is the only way to remove a stored login: there is no CLI unset for one and no remove control in Settings. `foundryd secret clear` takes only `gateway-url`.
- Proof through the UI lags: the machine page shows the stored logins once the machine reports again.
