# Changelog

All notable changes to this project will be documented in this file.
The project adheres to [Semantic Versioning](http://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Support debug (`{:?}`) and exponential (`{:e}`) formatting of `f32` and `f64` values.

## 0.2.0 - 2026-12-10

### Changed

- Bump minimum supported Rust version to 1.85 and switch to 2024 edition.

### Fixed

- Fix compilation error when using `compile_panic!` macro in the expression position.

## 0.1.0 - 2023-12-28

The initial release of `compile-fmt`.
