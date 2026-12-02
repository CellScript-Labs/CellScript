import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import { pathToFileURL } from "node:url";

const [binary, sampleCount = "20"] = process.argv.slice(2);
const samples = Number(sampleCount);
assert(binary && Number.isSafeInteger(samples) && samples >= 1, "usage: node measure_stdio.mjs <release-cellc> [samples]");

async function* readMessages(stdout) {
    let bytes = Buffer.alloc(0);
    for await (const chunk of stdout) {
        bytes = Buffer.concat([bytes, chunk]);
        while (true) {
            const separator = bytes.indexOf("\r\n\r\n");
            if (separator === -1) break;
            const header = bytes.subarray(0, separator).toString();
            const length = Number(/^Content-Length:\s*(\d+)\r?$/im.exec(header)?.[1]);
            assert(Number.isSafeInteger(length) && length > 0, header);
            const start = separator + 4;
            if (bytes.length < start + length) break;
            yield JSON.parse(bytes.subarray(start, start + length).toString());
            bytes = bytes.subarray(start + length);
        }
    }
}

const source = await readFile(new URL("./fixtures/role_references.cell", import.meta.url), "utf8");
const role = source.indexOf("orders: Order");
assert(role >= 0);
const line = source.slice(0, role).split("\n").length - 1;
const character = role - source.lastIndexOf("\n", role) - 1;
const uses = 128;
assert.equal([...source.matchAll(/selected\.orders/g)].length, uses);
const modules = 16;
const schema = "module schema;\npublic struct Entry { revision: u64, payload: Vec<u8>, }\n";
const root = await mkdtemp(join(tmpdir(), "cellscript-lsp-stdio-"));
const src = join(root, "src");

async function measure() {
    const main = pathToFileURL(join(src, "main.cell")).href;
    const dependency = pathToFileURL(join(src, "schema.cell")).href;
    const document = { uri: main };
    const child = spawn(binary, ["--lsp"], { stdio: ["pipe", "pipe", "inherit"] });
    const closed = new Promise(resolve => child.once("close", resolve));
    child.once("error", error => child.stdout.destroy(error));
    child.stdin.on("error", error => child.stdout.destroy(error));
    const deadline = setTimeout(() => child.kill("SIGKILL"), 30_000);
    const messages = readMessages(child.stdout);
    const send = message => {
        const body = JSON.stringify({ jsonrpc: "2.0", ...message });
        child.stdin.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
    };
    const next = async predicate => {
        while (true) {
            const { value: message, done } = await messages.next();
            assert(!done, "CellScript LSP closed before the expected response");
            if (predicate(message)) return message;
        }
    };
    const diagnostics = (uri, version, unknownField) => next(message => {
        if (message.method !== "textDocument/publishDiagnostics" ||
            message.params.uri !== uri || message.params.version !== version) return false;
        const errors = message.params.diagnostics.filter(diagnostic => diagnostic.severity === 1);
        return unknownField === undefined
            ? errors.length === 0
            : errors.some(diagnostic => diagnostic.message.includes(`unknown nested record field 'Entry.${unknownField}'`));
    });
    const open = (uri, text) => send({
        method: "textDocument/didOpen", params: { textDocument: { uri, text, languageId: "cellscript", version: 1 } },
    });
    const change = (uri, text) => send({
        method: "textDocument/didChange", params: { textDocument: { uri, version: 2 }, contentChanges: [{ text }] },
    });
    const timed = async (request, response) => {
        const start = performance.now();
        request();
        return [await response(), performance.now() - start];
    };
    const references = id => timed(
        () => send({
            id, method: "textDocument/references",
            params: { textDocument: document, position: { line, character }, context: { includeDeclaration: true } },
        }),
        async () => {
            const message = await next(message => message.id === id);
            assert.equal(message.error, undefined);
            assert.equal(message.result.length, uses + 1);
            assert(message.result.every(location => location.uri === main));
            assert.equal(new Set(message.result.map(location => JSON.stringify(location.range))).size, uses + 1);
            return message.result;
        },
    );
    try {
        send({ id: 1, method: "initialize", params: { capabilities: {}, rootUri: pathToFileURL(root).href } });
        assert.equal((await next(message => message.id === 1)).result.capabilities.referencesProvider, true);
        send({ method: "initialized", params: {} });
        const [, openMs] = await timed(() => open(main, source), () => diagnostics(main, 1));
        const [first, firstReferencesMs] = await references(2);
        const [repeat, repeatReferencesMs] = await references(3);
        assert.deepEqual(repeat, first);
        const changed = source.replace("entry.revision", "entry.missing");
        assert.notEqual(changed, source);
        const [, editMs] = await timed(() => change(main, changed), () => diagnostics(main, 2, "missing"));
        // Restore main at a new version before changing only the dependency.
        send({ method: "textDocument/didChange", params: { textDocument: { uri: main, version: 3 }, contentChanges: [{ text: source }] } });
        await diagnostics(main, 3);
        open(dependency, schema);
        await diagnostics(dependency, 1);
        const [, dependencyEditMs] = await timed(
            () => change(dependency, schema.replace("revision:", "changed:")),
            () => diagnostics(main, 3, "revision"),
        );
        assert.equal(await readFile(join(src, "schema.cell"), "utf8"), schema);
        send({ id: 4, method: "shutdown" });
        assert.equal((await next(message => message.id === 4)).error, undefined);
        send({ method: "exit" });
        child.stdin.end();
        assert.equal(await closed, 0);
        return { openMs, firstReferencesMs, repeatReferencesMs, editMs, dependencyEditMs };
    } finally {
        clearTimeout(deadline);
        child.kill();
        await closed;
    }
}

try {
    await mkdir(src);
    await writeFile(join(root, "Cell.toml"),
        '[package]\nname = "role_latency"\nversion = "0.1.0"\ncellscript_version = ">=0.33.0-alpha.1"\nedition = "2027"\n');
    await writeFile(join(src, "main.cell"), source);
    await writeFile(join(src, "schema.cell"), schema);
    for (let i = 1; i < modules; i += 1) {
        await writeFile(join(src, `extra${i}.cell`), `module extra${i};\npublic struct Extra${i} { value: u64, }\n`);
    }
    const timings = [];
    for (let i = 0; i < samples; i += 1) timings.push(await measure());
    const summary = Object.fromEntries(Object.keys(timings[0]).map(metric => {
        const sorted = timings.map(sample => sample[metric]).sort((a, b) => a - b);
        const percentile = ratio => sorted[Math.ceil(ratio * samples) - 1];
        return [metric, { p50: percentile(0.5), p95: percentile(0.95) }];
    }));
    console.log(JSON.stringify({ bytes: Buffer.byteLength(source), modules, uses, locations: uses + 1, samples, summary, timings }, null, 2));
} finally {
    await rm(root, { recursive: true, force: true });
}
