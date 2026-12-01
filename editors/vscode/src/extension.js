"use strict";

const vscode = require("vscode");

let client = null;

/**
 * Activate the IA Language extension and connect to `ia lsp` over stdio.
 * @param {vscode.ExtensionContext} context
 */
function activate(context) {
  const config = vscode.workspace.getConfiguration("ia");
  if (!config.get("lsp.enable", true)) {
    return;
  }

  let LanguageClient;
  let TransportKind;
  try {
    ({ LanguageClient, TransportKind } = require("vscode-languageclient/node"));
  } catch (_err) {
    // Syntax highlighting still works even without npm dependencies installed.
    return;
  }

  const serverCommand = config.get("server.path", "ia");
  const serverOptions = {
    run: { command: serverCommand, args: ["lsp"], transport: TransportKind.stdio },
    debug: { command: serverCommand, args: ["lsp"], transport: TransportKind.stdio },
  };

  const clientOptions = {
    documentSelector: [{ scheme: "file", language: "ia" }],
  };

  client = new LanguageClient(
    "iaLanguageServer",
    "IA Language Server",
    serverOptions,
    clientOptions
  );

  context.subscriptions.push(client.start());
}

function deactivate() {
  if (!client) {
    return undefined;
  }
  return client.stop();
}

module.exports = { activate, deactivate };
