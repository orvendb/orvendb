<p align="center">
  <a href="https://github.com/orvendb/orvendb">
    <img width="1920" height="750" alt="OrvenDB - The lifecycle-native speculative database for applications and AI Agents" src="https://github.com/user-attachments/assets/5f5a7fa8-e19a-4296-8e25-e0b6e8939d2f" />

  </a>
</p>

<p align="center">
  <a href="https://github.com/orvendb/orvendb"><img src="https://img.shields.io/badge/status-pre--alpha-748C70?style=flat-square" alt="Development Status" /></a>
  <a href="https://github.com/orvendb/orvendb/stargazers"><img src="https://img.shields.io/github/stars/orvendb/orvendb?style=flat-square" alt="GitHub Stars" /></a>
  <a href="https://github.com/orvendb/orvendb/blob/main/LICENSE"><img src="https://img.shields.io/github/license/orvendb/orvendb?style=flat-square" alt="License" /></a>
  <img src="https://img.shields.io/badge/language-Rust-748C70?style=flat-square&logo=rust&logoColor=white" alt="Rust" />
</p>

<p align="center">
  <a href="https://github.com/orvendb/orvendb/issues">Issues</a> ·
  <a href="https://github.com/orvendb/orvendb/releases">Releases</a>
</p>

OrvenDB is an open-source, self-hostable document database being built in Rust for applications and AI agents that need to manage changing data, explore alternative states, and safely commit decisions.

OrvenDB is designed to make data validity, dependency tracking, and alternative state evaluation explicit database primitives, rather than leaving them entirely to application code.

OrvenDB brings together native data lifecycles, lightweight writable database branches, shared computation across branches, and guarded commits in a single database engine.

> [!WARNING]
> OrvenDB is in early development. The features, architecture, and SDK examples below describe the planned system, not a production-ready release.

## Why OrvenDB?

Applications often implement expiration, dependency tracking, state transitions, and decision validation separately from their database. Applications that explore alternative outcomes must also manage isolated environments, duplicated computation, and reconciliation.

OrvenDB aims to address both problems at the database layer.

- **Lifecycle-native data:** Define when records are valid, how they depend on other records, and which state transitions are permitted.
- **Speculative execution:** Explore isolated writable alternatives from a shared database snapshot without changing production data.
- **Shared computation:** Reuse compatible query work across related alternatives rather than independently repeating the same calculations.
- **Live Decisions:** Revalidate the selected outcome against current production data, constraints, permissions, and approvals before committing it.

The intended workflow is **Fork, Explore, Evaluate, Validate, Commit**.

## Features

<p align="center">
  <img width="1920" height="1080" alt="OrvenDB Features" src="https://github.com/user-attachments/assets/7c7d227a-9a1f-4f62-850d-865801b33e17" />

</p>

## Use Cases

- **SaaS applications** : Subscriptions, access entitlements, approval workflows, temporary permissions, and business rules.
- **AI agents** : Explore alternative actions, maintain valid memory, and safely promote selected decisions into production.
- **Commerce and marketplaces** : Inventory reservations, expiring offers, seller verification, and dependent records.
- **Planning and simulation** : Compare purchasing strategies, schedules, resource allocations, and what-if scenarios.
- **Development environments** : Create isolated database branches for experiments, migrations, and recovery exercises.

## Architecture

OrvenDB is designed as a standalone database engine, not as a layer requiring PostgreSQL, MongoDB, Redis, or an external AI service.

| Component | Design |
|-----------|--------|
| Core | Rust and a Cargo workspace |
| Storage | Persistent copy-on-write pages and versioned branch roots, storage architecture subject to validation |
| Transactions | MVCC snapshots, conflict detection, and atomic commits |
| Query engine | OrvenQL, SQL-inspired query language, and structured SDK queries |
| Lifecycle engine | Validity, dependencies, state machines, and temporal history |
| Speculative engine | Writable branches, shared execution, comparison, and guarded promotion |
| Server | HTTP API with real-time streaming |
| Developer tools | CLI, TypeScript/JavaScript, Python and Rust SDKs, and OrvenDB Console |
| Deployment | Docker-based self-hosting |

The database core is intended to operate without an LLM, GPU, or paid inference API. Applications provide their own models, embeddings, business objectives, and candidate-generation logic.

## Getting Started

OrvenDB is currently being developed. Installation commands, Docker images, SDK packages, and documentation will be provided as the corresponding components become available.

## Contributing

Ideas, technical feedback, and contributions are welcome.

Before starting a substantial change, open a [GitHub issue](https://github.com/orvendb/orvendb/issues) to discuss its scope and architectural approach. Storage durability, transaction correctness, branch isolation, and lifecycle semantics are priorities.

## Contributors

Thank you to everyone who has contributed to this repository.

<a href="https://github.com/orvendb/orvendb/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=orvendb/orvendb" alt="Repository contributors" />
</a>

## License

[Apache License 2.0](LICENSE)
