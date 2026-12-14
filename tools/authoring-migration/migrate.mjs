// One-way, out-of-tree conversion of a frozen, local package closure.
// Build the reader against the historical compiler only. See README.md.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, lstatSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";

const [source, destination, environment, ...packages] = process.argv.slice(2);
if (!packages.length || !environment) throw Error("expected SOURCE OUTPUT ENVIRONMENT PACKAGE...");
const input = realpathSync(source);
const output = join(realpathSync(dirname(resolve(destination))), basename(resolve(destination)));
const old = realpathSync(process.env.OLD_CELLC);
const reader = realpathSync(process.env.OLD_READER);
const current = realpathSync(process.env.V17_CELLC);
const receipt = ".authoring-v17.json";
const inside = (parent, file) => file === parent || file.startsWith(parent + sep);
if (inside(input, output) || inside(output, input)) throw Error("select a separate output tree");
const run = (exe, args, cwd, options = {}) => execFileSync(exe, args, {
  encoding: "utf8", cwd, maxBuffer: 64 * 1024 * 1024, ...options,
});
const epoch = exe => JSON.parse(run(exe, ["language-contract", "--json"], input)).source_semantics;
if (!["authoring-v14", "authoring-v15"].some(suffix => epoch(old).endsWith(suffix)) || !epoch(current).endsWith("authoring-v17")) {
  throw Error("compiler epoch mismatch");
}
function files(root) {
  const names = [];
  function visit(path) {
    for (const name of readdirSync(path).sort()) {
      if ([".git", "build", "target", "node_modules", ".deps"].includes(name)) continue;
      const file = join(path, name);
      const info = lstatSync(file);
      if (info.isDirectory()) visit(file);
      else if (info.isFile()) names.push(relative(root, file));
      else throw Error("expected a regular file or directory at " + file);
    }
  }
  visit(root);
  return names;
}
const hash = file => createHash("sha256").update(readFileSync(file)).digest("hex");
const paths = files(input);
const cells = paths.filter(path => path.endsWith(".cell"));
if (!cells.length || cells.some(path => /[\r\n\t]/.test(path))) throw Error("ambiguous source set");
const roots = packages.map(pkg => relative(input, realpathSync(resolve(input, pkg))) || ".");
for (const name of paths.filter(name => name === "Cell.toml" || name.endsWith("/Cell.toml"))) {
  if (!roots.includes(dirname(name))) throw Error("include the complete local package graph, missing " + name);
}
if (new Set(roots).size !== roots.length) throw Error("duplicate package");
for (const pkg of roots) {
  const root = resolve(input, pkg);
  if (!inside(input, root) || !paths.includes(join(pkg, "Cell.toml")) || !paths.includes(join(pkg, "Cell.lock"))) {
    throw Error("expected a frozen package in the input at " + pkg);
  }
  // Inspect canonical v5 dependency coordinates before invoking lock. Restrict
  // this runner to a complete graph of relative path sources.
  const lock = readFileSync(join(root, "Cell.lock"), "utf8");
  for (const line of lock.split("\n")) {
    if (line.startsWith("[dependencies.") && line.includes(".source.") && !line.endsWith(".source.Path]")) {
      throw Error("non-local dependency in " + pkg);
    }
    if (!line.startsWith("path = ")) continue;
    const path = JSON.parse(line.slice(7));
    const dependency = resolve(root, path);
    if (isAbsolute(path) || !inside(input, dependency) || !roots.includes(relative(input, dependency) || ".")) {
      throw Error("include the local dependency of " + pkg + " at " + path);
    }
  }
}
function check(compiler, tree) {
  for (const pkg of roots) {
    const root = realpathSync(resolve(tree, pkg));
    if (!inside(realpathSync(tree), root)) throw Error("external package " + pkg);
    const args = ["check", "--frozen", "--json"];
    if (environment !== "-") args.push("--environment", environment);
    run(compiler, args, root);
    // All checks run inside a disposable staging tree. Compilation caches
    // contain absolute paths and must never be copied into the result.
    rmSync(join(root, ".cell", "build"), {recursive: true, force: true});
  }
}
const snapshot = tree => Object.fromEntries(files(tree).filter(path => path !== receipt).map(path => [path, hash(join(tree, path))]));
const prior = join(input, receipt);
if (existsSync(prior)) {
  const expected = JSON.parse(readFileSync(prior, "utf8"));
  if (JSON.stringify(snapshot(input)) !== JSON.stringify(expected.after)) throw Error("changed migrated tree");
  if (existsSync(output)) throw Error("output already exists");
  const staging = mkdtempSync(join(dirname(output), ".repeat-"));
  try {
    for (const name of paths) cpSync(join(input, name), join(staging, name));
    check(current, staging);
    if (JSON.stringify(snapshot(staging)) !== JSON.stringify(expected.after)) throw Error("changed migrated tree");
    renameSync(staging, output);
  } finally {
    rmSync(staging, {recursive: true, force: true});
  }
  process.exit(0);
}
if (existsSync(output)) throw Error("output already exists");
const before = snapshot(input);
const staging = mkdtempSync(join(dirname(output), ".migrate-"));
try {
  const original = join(staging, "original");
  for (const name of paths) cpSync(join(input, name), join(original, name));
  check(old, original);
  const tree = join(staging, "tree");
  const rewrites = join(staging, "sources");
  const inventory = run(reader, [rewrites], original, { input: cells.join("\n") + "\n" });
  for (const name of paths) {
    cpSync(join(name.endsWith(".cell") ? rewrites : original, name), join(tree, name));
  }
  // A regenerated lock may change source digests only. All graph coordinates,
  // manifest hashes, compiler requirements and chain identities must survive.
  const graph = file => readFileSync(file, "utf8").replace(/^source_hash = "[0-9a-f]{64}"$/gm, "");
  for (const pkg of roots) {
    const lock = join(pkg, "Cell.lock");
    run(current, ["lock", "--json"], join(tree, pkg));
    if (graph(join(input, lock)) !== graph(join(tree, lock))) throw Error("dependency graph changed in " + pkg);
  }
  check(current, tree);
  if (JSON.stringify(snapshot(input)) !== JSON.stringify(before)) throw Error("source changed during migration");
  const after = snapshot(tree);
  writeFileSync(join(tree, receipt), JSON.stringify({before, after, inventory: inventory.trimEnd().split("\n")}, null, 2) + "\n");
  renameSync(tree, output);
} finally {
  rmSync(staging, {recursive: true, force: true});
}
