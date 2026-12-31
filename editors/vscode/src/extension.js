'use strict';

// The Rhoella VS Code extension (rhoella/rhoella-rs#443): declares the
// Fluent (FTL) and MessageFormat 2 (MF2) languages, their TextMate
// grammars and language configurations, and launches the `rhoella-lsp`
// language server over stdio with `vscode-languageclient`.

const fs = require('fs');
const path = require('path');
const vscode = require('vscode');
const { LanguageClient, TransportKind } = require('vscode-languageclient/node');

/** @type {LanguageClient | undefined} */
let client;
/** @type {vscode.OutputChannel | undefined} */
let output;

function configuredPath() {
  const value = vscode.workspace.getConfiguration('rhoella').get('lsp.path', '');
  return typeof value === 'string' ? value.trim() : '';
}

// A platform binary placed beside the extension by a packaging step:
// bin/<platform>-<arch>/rhoella-lsp(.exe).
function bundledPath(context) {
  const platform = `${process.platform}-${process.arch}`;
  const exe = process.platform === 'win32' ? 'rhoella-lsp.exe' : 'rhoella-lsp';
  const candidate = path.join(context.extensionPath, 'bin', platform, exe);
  return fs.existsSync(candidate) ? candidate : '';
}

function serverCommand(context) {
  return (
    configuredPath() ||
    bundledPath(context) ||
    (process.platform === 'win32' ? 'rhoella-lsp.exe' : 'rhoella-lsp')
  );
}

function serverOptions(context) {
  return {
    command: serverCommand(context),
    args: ['--stdio'],
    transport: TransportKind.stdio,
  };
}

function clientOptions(context) {
  const checkReferences = vscode.workspace
    .getConfiguration('rhoella')
    .get('lsp.checkReferences', false);
  return {
    documentSelector: [
      { scheme: 'file', language: 'fluent' },
      { scheme: 'untitled', language: 'fluent' },
      { scheme: 'file', language: 'mf2' },
      { scheme: 'untitled', language: 'mf2' },
    ],
    outputChannel: output,
    initializationOptions: { checkReferences: Boolean(checkReferences) },
  };
}

async function startClient(context) {
  const options = serverOptions(context);
  client = new LanguageClient('rhoella', 'Rhoella Language Server', options, clientOptions(context));
  try {
    await client.start();
  } catch (error) {
    output.appendLine(`rhoella-lsp failed to start (${options.command}): ${error}`);
    const message =
      'Rhoella: could not start the language server. Install rhoella-lsp (cargo install rhoella, or the release archive) and make sure it is on PATH, or set rhoella.lsp.path.';
    const choice = await vscode.window.showErrorMessage(message, 'Open Settings');
    if (choice === 'Open Settings') {
      vscode.commands.executeCommand('workbench.action.openSettings', 'rhoella.lsp');
    }
    client = undefined;
  }
}

async function stopClient() {
  if (!client) {
    return;
  }
  const running = client;
  client = undefined;
  try {
    await running.stop();
  } catch (_error) {
    // already stopped
  }
}

async function restartClient(context) {
  await stopClient();
  await startClient(context);
}

function activate(context) {
  output = vscode.window.createOutputChannel('Rhoella LSP');
  context.subscriptions.push(output);
  context.subscriptions.push(
    vscode.commands.registerCommand('rhoella.restartServer', () => restartClient(context)),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration('rhoella.lsp')) {
        await restartClient(context);
      }
    })
  );
  startClient(context);
}

function deactivate() {
  return stopClient();
}

module.exports = { activate, deactivate };
