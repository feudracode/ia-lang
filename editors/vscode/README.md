# IA Language (`.ia`) — VS Code Extension & AI Editor Setup

Provides full syntax highlighting (TextMate grammar), bracket/comment rules, and live Language Server Protocol (`ia lsp`) integration with:

- Real-time type, effect (`[pure]` / `[io]` / `[unsafe]`), exhaustiveness, and contract diagnostics
- One-click **Quick Fixes** powered by IA's self-healing `suggested_patches`
- Hover signatures with effects & `requires`/`ensures` contracts
- Autocomplete for keywords, builtins, structs, enums, and functions
- Go-to-definition, document symbols, and canonical formatting (`ia fmt`)

## Install & Run Locally

1. Build and install the `ia` CLI into your `PATH`:

```bash
cargo install --path crates/ia-cli
```

2. Install extension dependencies and launch in VS Code Extension Development Host (or package with `vsce`):

```bash
cd editors/vscode
npm install
# Open editors/vscode in VS Code and press F5, or:
npx @vscode/vsce package
code --install-extension ia-lang-0.1.0.vsix
```

## Native AI Agent Integration (`ia mcp`)

Add IA's built-in MCP server to **Claude Code**, **Cursor**, or **Antigravity**:

```json
{
  "mcpServers": {
    "ia-lang": {
      "command": "ia",
      "args": ["mcp"]
    }
  }
}
```

Exposed MCP tools: `ia_check`, `ia_surface`, `ia_test`, `ia_fuzz`, and `ia_run`.
