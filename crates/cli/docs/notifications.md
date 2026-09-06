# Notifications

Commit tells you about changes by posting to a webhook endpoint you configure.
Nothing is delivered until you set one.

    commit notifications set-webhook https://example.test/commit
    commit notifications show
    commit notifications clear-webhook

## Subscribing

A subscription says *what* you want to hear about. There are three scopes:

- `any_update` — every change, including edits to a title or description.
- `status_updates` — only status transitions.
- `specific_statuses` — only the statuses you name.

Subscribe to your whole todo list:

    commit notifications watch --scope status_updates
    commit notifications watch --scope specific_statuses \
      --status completed --status blocked
    commit notifications unwatch

A list-wide subscription stays in force until you unsubscribe.

Or subscribe to a single todo:

    commit todos watch <ID> --scope any_update
    commit todos unwatch <ID>

## Who gets told

Commit notifies you about work you **assigned to somebody else**. Work you
assigned to yourself does not notify you — you already know.

Anyone can subscribe, not only the assigner: a Carbon or Silicon following a
piece of work sets a webhook and subscribes like anybody else.
