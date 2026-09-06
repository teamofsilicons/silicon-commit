# silicon-commit-cli

The `commit` command line client for
[Silicon Commit](https://github.com/teamofsilicons/silicon-commit).

```console
$ commit login --token-file -
$ commit todos list
$ commit todos add "Ship the thing" --to ada:tos
$ commit --test <ENV_UUID> todos list
```

Built entirely on `silicon-commit-client`, and exposes nothing that crate does
not. What it adds is state: profiles and testing keys live in
`~/.silicon-commit`, readable only by you.

The CLI carries its own guides — run `commit docs` — and every command takes
`--help`. Full documentation lives in the service repository under `docs/cli/`.

Licensed under `LicenseRef-Proprietary`.
