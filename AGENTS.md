# AGENTS.md — Working with the Blocks (`.blk`) Language

Welcome, Agent. **Blocks** is designed specifically for your reasoning loop and context window while remaining effortlessly readable for human reviewers.

## Golden Workflow for AI Agents (Zero Line-Number Fragility)

Never read or edit large `.blk` modules by raw line numbers when semantic block commands are available:

1. **Survey Module Context (`~75%` fewer tokens)**:
   ```bash
   blocks map path/to/module.blk --json
   ```
   Returns every block's semantic ID (`type:Name`, `enum:Name`, `const:NAME`, `fn:name`, `test:name`), 64-bit semantic hash, `intent`, `uses` capabilities, `require`/`ensure` contracts, and dependency graph.

2. **Extract Minimal Self-Contained Slice**:
   ```bash
   blocks inspect path/to/module.blk fn:target_name --json
   ```
   Returns only `fn:target_name`, the exact upstream types/functions it depends on, and the downstream `test` blocks covering it.

3. **Apply Atomic Self-Verifying Patch**:
   ```bash
   blocks patch path/to/module.blk fn:target_name --from /tmp/patch.blk --json
   ```
   Replaces (or inserts) the block by ID, formats canonically, runs static type/ownership/capability verification, and executes all inline `test` blocks and `require`/`ensure` contracts. **Automatically rolls back if any check or test fails** and returns structured diagnostics with `fix_hint`s.

4. **Audit Capability Footprint Before Handing Off to Humans**:
   ```bash
   blocks audit path/to/module.blk
   ```

## Core Syntax Rules (Preventing Hallucinations)
- **No semicolons `;`, no curly braces `{}`**: All blocks (`type`, `enum`, `fn`, `test`, `if`, `while`, `for`, `match`) close with `end`. (Map literals use `#{ "k": v }`).
- **Logical operators**: Use `and`, `or`, `not` (`!` is reserved exclusively for fallible return types `T ! E`).
- **Immutable by default**: `let x = 1` is immutable; `mut x = 1` is mutable.
- **Explicit in-place mutation (`inout`)**: Both function parameter (`inout items: List[Int]`) and call site (`push(inout items, 42)`) must write `inout`. Never alias an `inout` variable with another argument in the same call.
- **Named struct construction**: Always name fields (`User(id: 1, name: "Ada")`) so field order cannot be swapped accidentally.
- **Pure by default**: Side effects require `uses` on the function header (`uses io`, `uses fs.read`, `uses fs.write`, `uses env`, `uses time`, `uses rand`, `uses net`).
- **No `null`, no exceptions**: Use `T?` (`some x`, `none`) and `T ! E` (`ok x`, `err e`, postfix `?` propagation).
