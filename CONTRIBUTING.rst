Contributing to rtest
====================

Thank you for your interest in contributing to rtest! This document provides guidelines for contributors.

Getting Started
---------------

1. Fork the repository on GitHub
2. Clone your fork locally::

    git clone https://github.com/yourusername/rtest.git
    cd rtest

3. Initialize git submodules (required for ruff dependency)::

    git submodule update --init --recursive

4. Install development dependencies::

    uv sync --dev

5. Set up Rust toolchain::

    rustup update stable

Development Workflow
--------------------

1. Create a feature branch::

    git checkout -b feature/your-feature-name

2. Install in development mode::

    uv run maturin develop

3. Run tests to ensure everything works::

    uv run rtest tests/ --runner native
    cargo test

4. Make your changes following our coding standards

5. Run linting and type checking::

    uv run ruff format python/ tests/
    uv run ruff check python/ tests/
    uv run ty check python/ tests/ scripts/
    cargo fmt
    cargo clippy --all-targets --features extension-module -- -D warnings

6. Commit your changes using conventional commits::

    git commit -m "feat: add new feature description"

7. Push to your fork and create a pull request

Commit Messages
--------------

We use `Conventional Commits <https://www.conventionalcommits.org/>`_:

- ``feat: add new feature``
- ``fix: resolve bug``
- ``feat!: breaking change``
- ``docs: update documentation``

Common types: ``feat``, ``fix``, ``docs``, ``style``, ``refactor``, ``test``, ``chore``

Testing
-------

Run the full test suite::

    # Python tests
    uv run rtest tests/ --runner native
    
    # Rust tests
    cargo test
    
    # Integration tests
    uv run maturin develop
    uv run python -c "import rtest; print('Import successful')"

For maintainers, see the `Release Process`_ section below.

Release Process
---------------

*This section is for maintainers only.*

1. Set the new version and add its ``CHANGELOG.md`` section, following ``.claude/skills/release/SKILL.md``

2. Commit the release, then push it with its tag::

    git commit -am "chore: release vX.Y.Z"
    git tag vX.Y.Z
    git push origin main --tags

The ``v*`` tag starts ``.github/workflows/release.yml``, which builds the wheels and the source distribution, publishes
them to PyPI through trusted publishing, and creates the GitHub release with generated notes. The same workflow can be
started by hand for an existing tag.

Troubleshooting
~~~~~~~~~~~~~~~

**Build failures**: Check Rust toolchain and Python environment::

    rustup update
    cargo check
    uv run maturin build --release

**"File already exists" on upload**: PyPI already has that version. Check that every file listed in the release skill was
bumped.

Community
---------

- **Issues**: Report bugs and request features on GitHub
- **Security**: Report security issues privately via GitHub Security tab

Code of Conduct
---------------

This project follows the `Contributor Covenant Code of Conduct <https://www.contributor-covenant.org/version/2/1/code_of_conduct/>`_. 
By participating, you agree to uphold this code.

License
-------

By contributing to rtest, you agree that your contributions will be licensed under the MIT License.