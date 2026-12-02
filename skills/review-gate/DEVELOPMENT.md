# Development

## Settings loader

`refresh/refresh-consumer.sh` and the github-repository-settings package source the same [settings parser](../github-repository-settings/scripts/lib/settings.sh).

## Consumer refresh

The refresh scripts and their suites live in the repository's `refresh/` tree. They run from a kendex release checkout. The refresh adoption and publication contracts remain in [references/adoption.md](references/adoption.md#automatic-consumer-refresh).

The refresh report's Consumer settings section reads [`refresh/retired-settings.json`](../../refresh/retired-settings.json).

- A change that retires a settings key a consumer may have committed adds it under `keys`.
- A rename also maps it to the new key under `successors`.
- A change that replaces a default an install wrote into the consumer's file adds the old value under `values` for its key.
