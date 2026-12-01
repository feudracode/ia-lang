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
  try {
    ({ LanguageClient } = require("vscode-languageclient/node"));
  } catch (_err) {
    // Syntax highlighting still works even without npm dependencies installed.
    return;
  }

  const serverCommand = config.get("server.path", "ia");
  const serverOptions = {
    run: { command: serverCommand, args: ["lsp"] },
    debug: { command: serverCommand, args: ["lsp"] },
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

  // vscode-languageclient v9: start() returns Promise<void>, not a Disposable.
  client.start().catch((err) => {
    vscode.window.showErrorMessage(`IA Language Server failed to start: ${err.message || err}`);
  });
  context.subscriptions.push({
    dispose: () => {
      if (client) {
        return client.stop();
      }
      return undefined;
    },
  });
}

function deactivate() {
  if (!client) {
    return undefined;
  }
  return client.stop();
}

module.exports = { activate, deactivate };
