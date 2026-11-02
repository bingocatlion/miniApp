# Changelog

All notable changes to the Owl SDK WASM bindings will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Comprehensive TypeScript definitions with full API coverage
- Multi-target npm package support (web, nodejs, bundler, no-modules)
- Webpack, Rollup, and Vite bundler compatibility configurations
- Bundle size optimization with < 2MB gzipped requirement
- ESLint and Prettier configurations for code quality
- Comprehensive README with examples and API documentation
- Bundle size checking script for CI/CD validation
- Support for ES modules and CommonJS exports
- TypeScript configuration for development
- Performance timer utilities for benchmarking

### Changed
- Enhanced package.json with proper exports configuration
- Improved build script with TypeScript definitions copying
- Updated WASM optimization settings for smaller bundle size

### Fixed
- TypeScript type definitions alignment with WASM bindings
- Module resolution for different bundler environments
- Cross-platform compatibility issues

## [0.1.0] - 2024-01-06

### Added
- Initial WASM bindings implementation
- Authentication manager with login/logout functionality
- File client and manager with upload/download capabilities
- Messaging client with WebSocket connectivity
- IndexedDB storage manager for persistent data
- Cache manager with TTL and size limits
- Batch operations for efficient bulk operations
- Performance measurement utilities
- Multi-threaded and single-threaded runtime support
- Comprehensive error handling and logging
- Progress callbacks for file operations
- Connection state management for messaging
- Utility functions for common operations

### Security
- Secure credential handling and storage
- Input validation for all API endpoints
- Memory safety with proper resource cleanup