# iced_richedit

A rich text editor widget for [iced](https://iced.rs/). 

> **Actively under development. Not ready for production use.**

## Documentation

[Read the documentation](https://shuaixr.github.io/iced_richedit/)

## Dependencies

This project uses iced `0.15.0-dev`. There will be no stable release before iced 0.15 is released.

## Try the example

```shell
cargo run --example basic --features example-basic
```

## Development

```shell
cargo check
cargo test --features renderer-tests --lib --tests
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
```
