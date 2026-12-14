// Parse only tracked files from the pinned checkout. Never start the application.
const fs = require("node:fs");
const path = require("node:path");
const ts = require(path.resolve("node_modules/typescript"));
const sites = [];
const lifecycle = new Set([
    "on", "once", "off", "emit", "addListener", "removeListener", "removeAllListeners",
    "startup", "shutdown", "doShutdown", "init", "preInit", "start", "stop", "restart",
    "listen", "connect", "disconnect", "reconnect", "close", "end", "destroy", "dropAllSubscribers",
    "spawn", "kill", "exit", "terminate", "pause", "resume", "reset", "refresh", "reconfigure",
    "setTimeout", "setInterval", "clearInterval", "clearTimeout", "updateState", "setState",
    "setStatus", "transitionTo", "parseAndUpdateState", "updateInternalState", "registerSubscriber",
    "unregisterSubscriber", "notifySubscribers", "handleUncleanDisconnect", "handleConfigUpdated",
    "subscribe", "unsubscribe", "retryHandshakeHelper", "checkNetworkStateAndReschedule"
]);
function isLifecycle(name) {
    return lifecycle.has(name) || /^(on|emit|schedule|start|stop|unsubscribe|init)[A-Z]/.test(name);
}
for (const file of JSON.parse(fs.readFileSync(0, "utf8"))) {
    const source = ts.createSourceFile(file, fs.readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true);
    if (source.parseDiagnostics.length) throw Error("Cannot parse " + file);
    const ui = file.startsWith("frontend/");
    function visit(node) {
        function add(kind, name, value = "") {
            const line = source.getLineAndCharacterOfPosition(node.getStart()).line + 1;
            sites.push({file, line, kind, name, value});
        }
        if (ui && ts.isJsxAttribute(node)) {
            const key = node.name.getText();
            const handler = node.initializer?.expression;
            if (/^(on|set)[A-Z]/.test(key) || ["action", "hide", "interact", "path", "to", "href"].includes(key)
                || (handler && (ts.isArrowFunction(handler) || ts.isFunctionExpression(handler)))) {
                add("ui", node.parent.parent.tagName.getText() + "." + key, node.initializer?.getText());
            }
        }
        if (ts.isCallExpression(node)) {
            const expr = node.expression.getText();
            const fn = expr.split(".").pop();
            const arg = node.arguments[0];
            if (!ui && /^(?:this\.(?:app|router|expressApp)|app)\.(get|put|delete|post|patch|all|use|head|options)$/.test(expr)) {
                if (arg && ts.isStringLiteral(arg)) {
                    add(fn === "use" ? "mount" : "endpoint", fn, arg.text);
                } else if (fn !== "use") throw Error("Dynamic endpoint " + file);
            }
            if (!ui && expr === "express.static") add("endpoint", "static", "/");
            if (ui && /^(navigate|mutate|mutateAsync|addEventListener|dispatchEvent|pushState|replaceState)$/.test(fn)) {
                add("ui", expr, node.arguments.map(a => a.getText()).join(", "));
            }
            if (!ui && (isLifecycle(fn) || (fn === "bind" && arg?.getText() !== "this"))) {
                add("lifecycle", expr, arg && !ts.isFunctionLike(arg) ? arg.getText() : "");
            }
        }
        if (!ui && ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken
            && /\.(state|status|[a-zA-Z]+State|[a-zA-Z]+Status|busy|connected|running|initialized|active|enabled)$/i.test(node.left.getText())) {
            add("lifecycle", node.left.getText(), node.right.getText());
        }
        if (!ui && ts.isMethodDeclaration(node) && isLifecycle(node.name.getText())) {
            add("lifecycle", "method." + node.name.getText());
        }
        ts.forEachChild(node, visit);
    }
    visit(source);
}
process.stdout.write(JSON.stringify(sites));
