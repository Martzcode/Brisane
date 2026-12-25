# Brisane

Brisane is a lightweight and secure web browser written in Rust.

> **Status:** early development. Brisane loads and displays web pages, and you can interact with them using the mouse and keyboard. Tabs, page dialogs, context menus and page clipboard shortcuts are not supported yet.

## Goals

- **Secure**: isolation of processes and untrusted content, no protection disabled by default, external input always treated as untrusted.
- **Lightweight**: few dependencies, small memory and disk footprint, fast startup.
- **Replaceable components**: the rendering engine and the UI toolkit are isolated behind project-owned traits so they can be swapped later.

## Stack

- Language: [Rust](https://www.rust-lang.org/)
- Rendering engine: [Servo](https://servo.org/)
- User interface: [egui](https://github.com/emilk/egui)

Servo and egui are only used by dedicated adapter modules. The application core depends on abstractions, never directly on them.

## Building

Requires a recent stable Rust toolchain.

```sh
cargo build
cargo run
```

## Development

Before submitting changes, run:

```sh
cargo fmt
cargo clippy -- -D warnings
cargo test
```

Contributor and agent conventions (branching, commits, security rules) are described in [agent.md](agent.md).

## License

Licensed under the Apache License 2.0. See [LICENSE](LICENSE).
