import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const chart = fileURLToPath(new URL("../", import.meta.url));
function render(...overrides) {
  const cmd = ["template", "arsenal", chart, "-f", chart + "examples/multi-node.yaml"];
  for (const value of overrides) cmd.push("--set", value);
  const { status, error, stderr, stdout } = spawnSync("helm", cmd, { encoding: "utf8" });
  if (error) throw error;
  return { status, stderr, stdout };
}

test("active replicas share one store and upgrade without removing the last ready Pod", () => {
  const { status, stderr, stdout } = render();
  assert.equal(status, 0, stderr);
  for (const field of ["replicas: 2", "type: RollingUpdate", "maxUnavailable: 0", "kind: PodDisruptionBudget",
    "maxUnavailable: 1", "claimName: arsenal-shared", "name: ARSENAL_MULTI_NODE", "name: INDENTIADB_TOKEN", "name: JWT_SECRET"]) {
    assert.ok(stdout.includes(field), field);
  }
  assert.doesNotMatch(stdout, /kind: StatefulSet|type: Recreate/);
});

test("one replica preserves the original strategy", () => {
  const { status, stderr, stdout } = render("replicaCount=1", "persistence.accessModes[0]=ReadWriteOnce");
  assert.equal(status, 0, stderr);
  assert.match(stdout, /type: Recreate/);
  assert.doesNotMatch(stdout, /kind: PodDisruptionBudget|name: ARSENAL_MULTI_NODE/);
});

for (const [label, expected, ...flags] of [
  ["embedded IndentiaDB", /shared external IndentiaDB/, "database.embedded.enabled=true", "database.embedded.passwordSecret.name=example"],
  ["per-Pod storage", /ReadWriteMany/, "persistence.enabled=false"],
  ["single-writer volume", /ReadWriteMany/, "persistence.accessModes[0]=ReadWriteOnce"],
  ["native runtime", /runtime=full/, "runtime=indentiadb"],
  ["disabling coordination", /managed by the chart/, "backend.extraEnv.ARSENAL_MULTI_NODE=false"],
]) {
  test("rejects " + label + " with multiple replicas", () => {
    const { status, stderr } = render(...flags);
    assert.notEqual(status, 0);
    assert.match(stderr, expected);
  });
}
