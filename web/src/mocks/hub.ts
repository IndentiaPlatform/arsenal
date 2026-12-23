import { http, HttpResponse } from "msw";
import type {
  AccessRequest,
  Collection,
  Discussion,
  HubDatasetInfo,
  HubModelInfo,
  HubRepo,
  ImportJob,
  OllamaKey,
  TreeEntry,
} from "../api/hub";

const now = "2026-12-18T09:30:00.000Z";
const commit = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const sha = "9".repeat(64);

const repo = (r: Partial<HubRepo> & Pick<HubRepo, "type" | "namespace" | "name">): HubRepo => ({
  id: `${r.namespace}/${r.name}`,
  path: `${r.namespace}/${r.name}`,
  visibility: "public",
  owner: r.namespace,
  description: "",
  license: null,
  task: null,
  library: null,
  tags: [],
  gated: null,
  mirror: false,
  downloads: 0,
  likes: 0,
  created: now,
  updated: now,
  ...r,
});

const state = {
  repos: [
    repo({
      type: "model",
      namespace: "acme",
      name: "tiny-llama",
      description: "A tiny instruction-tuned Llama for Dutch chat, available as safetensors and GGUF.",
      license: "apache-2.0",
      task: "text-generation",
      library: "transformers",
      tags: ["llama", "dutch", "chat"],
      downloads: 1240,
      likes: 42,
    }),
    repo({
      type: "model",
      namespace: "acme",
      name: "gated-gguf",
      visibility: "internal",
      description: "Gated GGUF model used for internal evaluations.",
      license: "llama3",
      task: "text-generation",
      library: "gguf",
      tags: ["gguf", "gated"],
      gated: { mode: "manual" },
      downloads: 310,
      likes: 11,
    }),
    repo({
      type: "model",
      namespace: "research",
      name: "embed-mini",
      visibility: "private",
      description: "Small embedding model.",
      task: "feature-extraction",
      library: "sentence-transformers",
      tags: ["embeddings"],
    }),
    repo({
      type: "dataset",
      namespace: "acme",
      name: "dutch-reviews",
      description: "Curated Dutch product reviews with sentiment labels for evaluation.",
      license: "cc-by-4.0",
      task: "text-classification",
      tags: ["nl", "reviews", "sentiment"],
      downloads: 540,
      likes: 18,
    }),
    repo({
      type: "dataset",
      namespace: "acme",
      name: "medical-qa",
      visibility: "private",
      description: "Private medical QA pairs.",
      license: "mit",
      tags: ["qa", "medical"],
      gated: { mode: "automatic" },
    }),
  ] as HubRepo[],
  files: {
    "acme/tiny-llama": [
      { type: "file", path: "README.md", size: 420, oid: "1".repeat(40) },
      { type: "file", path: "config.json", size: 310, oid: "2".repeat(40) },
      { type: "file", path: "model.safetensors", size: 4_400_000_000, oid: "3".repeat(40), lfs: { oid: sha, size: 4_400_000_000 } },
      { type: "file", path: "tokenizer.json", size: 28_000, oid: "4".repeat(40) },
    ],
    "acme/gated-gguf": [
      { type: "file", path: "README.md", size: 180, oid: "5".repeat(40) },
      { type: "file", path: "tiny-llama-Q4_K_M.gguf", size: 1_100_000_000, oid: "6".repeat(40), lfs: { oid: "7".repeat(64), size: 1_100_000_000 } },
      { type: "file", path: "tiny-llama-Q8_0.gguf", size: 2_100_000_000, oid: "8".repeat(40), lfs: { oid: "b".repeat(64), size: 2_100_000_000 } },
    ],
    "acme/dutch-reviews": [
      { type: "file", path: "README.md", size: 340, oid: "a".repeat(40) },
      { type: "file", path: "data/train.csv", size: 182_000, oid: "b".repeat(40) },
      { type: "file", path: "data/test.csv", size: 44_000, oid: "c".repeat(40) },
    ],
  } as Record<string, TreeEntry[]>,
  text: {
    "acme/tiny-llama/README.md":
      "---\nlicense: apache-2.0\npipeline_tag: text-generation\nlibrary_name: transformers\n---\n\n# Tiny Llama (Dutch)\n\nA small instruction-tuned model for Dutch chat.\n\n## Usage\n\n```python\nfrom transformers import AutoModelForCausalLM\nmodel = AutoModelForCausalLM.from_pretrained(\"acme/tiny-llama\")\n```\n\n- Apache-2.0 licensed\n- 1.1B parameters\n- 8K context window\n",
    "acme/tiny-llama/config.json": JSON.stringify(
      { architectures: ["LlamaForCausalLM"], model_type: "llama", torch_dtype: "bfloat16", max_position_embeddings: 8192 },
      null,
      2,
    ),
    "acme/gated-gguf/README.md": "# Gated GGUF model\n\nAvailable after access approval.\n",
    "acme/gated-gguf/tiny-llama-Q4_K_M.gguf": "GGUF binary preview",
    "acme/dutch-reviews/README.md": "# Dutch reviews\n\nDataset with train and test splits.\n",
    "acme/dutch-reviews/data/train.csv": "text,label,rating\nGeweldig product,positive,5\nNiet aan te raden,negative,1\n",
  } as Record<string, string>,
  collections: [
    {
      id: "acme/nederlandse-llms",
      slug: "nederlandse-llms",
      owner: "acme",
      title: "Nederlandse LLMs",
      description: "Onze favoriete open modellen voor de Nederlandse taal.",
      private: false,
      items: [
        {
          id: "11111111-1111-4111-8111-111111111111",
          uuid: "11111111-1111-4111-8111-111111111111",
          type: "model",
          item_type: "model",
          item_id: "acme/tiny-llama",
          note: "Beste kleine chatmodel",
          position: 0,
          created: now,
        },
      ],
      created: now,
      updated: now,
    },
  ] as Collection[],
  discussions: [
    {
      num: 1,
      title: "Add GGUF quantization",
      status: "open",
      is_pull_request: true,
      author: "bob",
      created: now,
      updated: now,
      comments: [
        { id: "c1", author: "bob", body: "Q4_K_M is ready for review.", created: now },
      ],
      events: [{ id: "e1", author: "bob", body: "Opened pull request to add GGUF files.", created: now }],
      merged: false,
      repo: "acme/tiny-llama",
    },
  ] as (Discussion & { repo: string })[],
  access: [
    {
      id: "req1",
      repo: "model/acme/gated-gguf",
      repo_type: "model",
      ns: "acme",
      name: "gated-gguf",
      user: "bob",
      state: "pending",
      fields: { message: "Need access for internal evals" },
      created: now,
    },
  ] as AccessRequest[],
  keys: [
    {
      id: "key1",
      name: "laptop",
      public_key: "sshed25519placeholder",
      created: now,
    },
  ] as OllamaKey[],
  importJobs: [
    {
      id: "imp-demo-1",
      kind: "huggingface",
      state: "completed",
      phase: "completed",
      url: "https://huggingface.co/acme/tiny-llama",
      repo_type: "model",
      namespace: "acme",
      name: "tiny-llama",
      revision: "main",
      total_files: 4,
      completed_files: 4,
      bytes_total: 4_400_028_000,
      bytes_done: 4_400_028_000,
      current_path: null,
      error: null,
      result: { commit, repo_url: "/models/acme/tiny-llama", files: 4 },
      actor: "admin",
      created: now,
      updated: now,
      started: now,
      finished: now,
    },
  ] as ImportJob[],
};

const modelInfo: Record<string, HubModelInfo> = {
  "acme/tiny-llama": {
    id: "acme/tiny-llama",
    modelId: "acme/tiny-llama",
    author: "acme",
    sha: commit,
    lastModified: now,
    private: false,
    gated: false,
    downloads: 1240,
    likes: 42,
    tags: ["llama", "dutch", "chat"],
    pipeline_tag: "text-generation",
    library_name: "transformers",
    cardData: { license: "apache-2.0", task_categories: "text-generation" },
    siblings: state.files["acme/tiny-llama"].map((f) => ({ rfilename: f.path, size: f.size, blobId: f.oid })),
    usedStorage: 4_400_028_000,
    config: { architectures: ["LlamaForCausalLM"], model_type: "llama" },
  },
  "acme/gated-gguf": {
    id: "acme/gated-gguf",
    modelId: "acme/gated-gguf",
    author: "acme",
    sha: commit,
    lastModified: now,
    private: true,
    gated: true,
    downloads: 310,
    likes: 11,
    tags: ["gguf", "gated"],
    pipeline_tag: "text-generation",
    library_name: "gguf",
    cardData: { license: "llama3" },
    siblings: state.files["acme/gated-gguf"].map((f) => ({ rfilename: f.path, size: f.size, blobId: f.oid })),
    usedStorage: 3_200_000_000,
  },
};

const indexes: Record<string, Record<string, unknown>> = {
  "acme/tiny-llama": {
    model: "acme/tiny-llama",
    commit,
    created: now,
    tags: ["llama", "dutch", "chat"],
    license: "apache-2.0",
    task: "text-generation",
    library: "transformers",
    datasets: [],
    architecture: "LlamaForCausalLM",
    dtype: "bfloat16",
    quantization: null,
    context_length: 8192,
    chat_template: true,
    parameter_count: 1_100_000_000,
    tensor_count: 290,
    weights: 1,
    formats: ["safetensors"],
    files: 4,
    downloads: 1240,
    likes: 42,
    gated: false,
    private: false,
    safetensors: { parameters: { BF16: 1_100_000_000 }, total: 1_100_000_000 },
    gguf: null,
  },
  "acme/gated-gguf": {
    model: "acme/gated-gguf",
    commit,
    created: now,
    tags: ["gguf", "gated"],
    license: "llama3",
    task: "text-generation",
    library: "gguf",
    datasets: [],
    architecture: "llama",
    dtype: null,
    quantization: "Q4_K_M",
    context_length: 8192,
    chat_template: true,
    parameter_count: 1_100_000_000,
    tensor_count: 290,
    weights: 2,
    formats: ["gguf"],
    files: 3,
    downloads: 310,
    likes: 11,
    gated: true,
    private: true,
    safetensors: null,
    gguf: {
      format: "gguf",
      version: 3,
      tensor_count: 290,
      metadata_count: 24,
      architecture: "llama",
      name: "Tiny Llama",
      quantization: "Q4_K_M",
      file_type: 15,
      context_length: 8192,
      parameter_count: 1_100_000_000,
      chat_template: true,
      metadata: { "general.architecture": "llama", "general.name": "Tiny Llama", "llama.context_length": 8192 },
      tensors: [{ name: "token_embd.weight", shape: [32000, 2048], type: 12, offset: 0 }],
    },
  },
};

const quants: Record<string, { quant: string; total_bytes: number; files: { path: string; size: number; sha256: string }[] }[]> = {
  "acme/tiny-llama": [],
  "acme/gated-gguf": [
    { quant: "Q4_K_M", total_bytes: 1_100_000_000, files: [{ path: "tiny-llama-Q4_K_M.gguf", size: 1_100_000_000, sha256: "7".repeat(64) }] },
    { quant: "Q8_0", total_bytes: 2_100_000_000, files: [{ path: "tiny-llama-Q8_0.gguf", size: 2_100_000_000, sha256: "b".repeat(64) }] },
  ],
};

const datasetInfo: Record<string, HubDatasetInfo> = {
  "acme/dutch-reviews": {
    id: "datasets/acme/dutch-reviews",
    datasetId: "acme/dutch-reviews",
    author: "acme",
    sha: commit,
    lastModified: now,
    private: false,
    gated: false,
    downloads: 540,
    likes: 18,
    tags: ["nl", "reviews", "sentiment"],
    cardData: { license: "cc-by-4.0", task_categories: "text-classification" },
    siblings: state.files["acme/dutch-reviews"].map((f) => ({ rfilename: f.path, size: f.size, blobId: f.oid })),
    configs: { default: { splits: { train: { num_rows: 1200 }, test: { num_rows: 300 } } } },
  },
  "acme/medical-qa": {
    id: "datasets/acme/medical-qa",
    datasetId: "acme/medical-qa",
    author: "acme",
    sha: commit,
    lastModified: now,
    private: true,
    gated: true,
    tags: ["qa", "medical"],
    cardData: { license: "mit" },
    siblings: [],
    configs: { default: { splits: {} } },
  },
};

const splitDefs = [
  { dataset: "acme/dutch-reviews", config: "default", split: "train", num_rows: 1200, num_bytes: 182_000 },
  { dataset: "acme/dutch-reviews", config: "default", split: "test", num_rows: 300, num_bytes: 44_000 },
];

const rowData: Record<string, Record<string, unknown>[]> = {
  train: Array.from({ length: 120 }, (_, i) => ({
    text: `Geweldig product nummer ${i + 1}`,
    label: i % 3 === 0 ? "neutral" : i % 2 === 0 ? "negative" : "positive",
    rating: (i % 5) + 1,
  })),
  test: Array.from({ length: 40 }, (_, i) => ({
    text: `Testreview ${i + 1}`,
    label: i % 2 === 0 ? "positive" : "negative",
    rating: (i % 5) + 1,
  })),
};

const features = [
  { feature_idx: 0, name: "text", type: { dtype: "Value('string')", _type: "Value" } },
  { feature_idx: 1, name: "label", type: { dtype: "Value('string')", _type: "Value" } },
  { feature_idx: 2, name: "rating", type: { dtype: "Value('int64')", _type: "Value" } },
];

function rowsPayload(_split: string, offset: number, length: number, rows: Record<string, unknown>[]) {
  return {
    features,
    rows: rows.slice(offset, offset + length).map((row, i) => ({ row_idx: offset + i, row, truncated_cells: [] })),
    num_rows_total: rows.length,
    num_rows_per_page: length,
    partial: false,
  };
}

function filterRows(where: string, rows: Record<string, unknown>[]) {
  const trimmed = where.trim();
  if (!trimmed) return rows;
  let col = "";
  let val = "";
  let neq = false;
  let like = false;
  if (trimmed.includes(" LIKE ") || trimmed.includes(" like ")) {
    const parts = trimmed.split(/ LIKE | like /);
    col = parts[0].trim().replace(/["']/g, "");
    val = parts[1]?.trim().replace(/["']/g, "");
    like = true;
  } else if (trimmed.includes("!=") || trimmed.includes("<>")) {
    const parts = trimmed.split(/!=|<>/);
    col = parts[0].trim().replace(/["']/g, "");
    val = parts[1]?.trim().replace(/["']/g, "");
    neq = true;
  } else if (trimmed.includes("=")) {
    const parts = trimmed.split("=");
    col = parts[0].trim().replace(/["']/g, "");
    val = parts[1]?.trim().replace(/["']/g, "");
  }
  if (!col) return rows;
  return rows.filter((r) => {
    const got = String(r[col] ?? "");
    if (like) return got.toLowerCase().includes(val.replace(/%/g, "").toLowerCase());
    return neq ? got !== val : got === val;
  });
}

export const hubHandlers = [
  http.get("*/api/hub/repos", ({ request }) => {
    const url = new URL(request.url);
    const type = url.searchParams.get("type");
    const q = url.searchParams.get("q")?.toLowerCase();
    const items = state.repos
      .filter((r) => !type || r.type === type)
      .filter((r) => !q || `${r.path} ${r.description} ${r.tags.join(" ")}`.toLowerCase().includes(q));
    return HttpResponse.json({ items, facets: {}, next_cursor: null });
  }),
  http.post("*/api/hub/repos", async ({ request }) => {
    const body = (await request.json()) as Partial<HubRepo>;
    const created = repo({
      type: (body.type as HubRepo["type"]) ?? "model",
      namespace: body.namespace ?? "acme",
      name: body.name ?? `repo-${state.repos.length + 1}`,
      visibility: (body.visibility as HubRepo["visibility"]) ?? "public",
      description: body.description ?? "",
      license: body.license ?? null,
      task: body.task ?? null,
      library: body.library ?? null,
      tags: body.tags ?? [],
      gated: body.gated ?? null,
    });
    state.repos.unshift(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.get("*/api/hub/repos/:type/:ns/:name", ({ params }) => {
    const r = state.repos.find((x) => x.type === params.type && x.namespace === params.ns && x.name === params.name);
    return r ? HttpResponse.json(r) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.patch("*/api/hub/repos/:type/:ns/:name", async ({ params, request }) => {
    const r = state.repos.find((x) => x.type === params.type && x.namespace === params.ns && x.name === params.name);
    if (!r) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const patch = (await request.json()) as Partial<HubRepo>;
    Object.assign(r, patch, { updated: new Date().toISOString() });
    return HttpResponse.json(r);
  }),
  http.delete("*/api/hub/repos/:type/:ns/:name", ({ params }) => {
    state.repos = state.repos.filter((x) => !(x.type === params.type && x.namespace === params.ns && x.name === params.name));
    return new HttpResponse(null, { status: 204 });
  }),

  http.get("*/api/models", () =>
    HttpResponse.json([
      {
        id: "acme/tiny-llama",
        modelId: "acme/tiny-llama",
        author: "acme",
        sha: commit,
        lastModified: now,
        private: false,
        gated: false,
        downloads: 1240,
        likes: 42,
        tags: ["llama", "dutch", "chat"],
        pipeline_tag: "text-generation",
        library_name: "transformers",
        cardData: { license: "apache-2.0" },
      },
      {
        id: "legacy/classic-model",
        modelId: "legacy/classic-model",
        author: "legacy",
        sha: commit,
        lastModified: now,
        private: false,
        gated: false,
        downloads: 12,
        likes: 1,
        tags: ["classic"],
        pipeline_tag: "text-generation",
        library_name: "transformers",
        cardData: { license: "mit" },
      },
    ]),
  ),
  http.get("*/api/models/:ns/:name/refs", () => HttpResponse.json({ branches: [{ name: "main", ref: "refs/heads/main", targetCommit: commit }], tags: [], converts: [] })),
  http.get("*/api/models/:ns/:name/tree/:rev", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    return HttpResponse.json(state.files[key] ?? []);
  }),
  http.get("*/api/models/:ns/:name/resolve/:rev/*", ({ request }) => {
    const url = new URL(request.url);
    const match = /\/api\/models\/([^/]+)\/([^/]+)\/resolve\/[^/]+\/(.+)$/.exec(url.pathname);
    const key = match ? `${decodeURIComponent(match[1])}/${decodeURIComponent(match[2])}/${decodeURIComponent(match[3])}` : "";
    const text = state.text[key];
    return text !== undefined ? HttpResponse.text(text) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.get("*/api/models/:ns/:name", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    const info = modelInfo[key];
    return info ? HttpResponse.json(info) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.get("*/api/hub/models/:ns/:name/index", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    const idx = indexes[key];
    return idx ? HttpResponse.json(idx) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.get("*/api/hub/models/:ns/:name/quants", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    return HttpResponse.json({ quants: quants[key] ?? [] });
  }),
  http.get("*/api/hub/models/:ns/:name/dependencies", () => HttpResponse.json({ needs: [], needed_by: [] })),
  http.get("*/api/hub/models/:ns/:name/stats", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    const idx = indexes[key] as { downloads?: number; likes?: number } | undefined;
    return HttpResponse.json({ downloads: idx?.downloads ?? 0, likes: idx?.likes ?? 0, by_day: [] });
  }),
  http.get("*/api/hub/models/:ns/:name/header", ({ params, request }) => {
    const url = new URL(request.url);
    const path = url.searchParams.get("path") ?? "";
    if (path.endsWith(".gguf")) {
      return HttpResponse.json((indexes[`${String(params.ns)}/${String(params.name)}`] as { gguf?: unknown })?.gguf ?? { format: "gguf" });
    }
    return HttpResponse.json({
      format: "safetensors",
      tensor_count: 290,
      total_parameters: 1_100_000_000,
      dtype: "BF16",
      dtypes: { BF16: 2_200_000_000 },
      header_size: 28_000,
      data_size: 4_400_000_000,
      tensors: {
        "model.embed_tokens.weight": { dtype: "BF16", shape: [32000, 2048] },
        "model.layers.0.self_attn.q_proj.weight": { dtype: "BF16", shape: [2048, 2048] },
      },
    });
  }),

  http.get("*/api/datasets/:ns/:name/refs", () => HttpResponse.json({ branches: [{ name: "main", ref: "refs/heads/main", targetCommit: commit }] })),
  http.get("*/api/datasets/:ns/:name/tree/:rev", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    return HttpResponse.json(state.files[key] ?? []);
  }),
  http.get("*/api/datasets/:ns/:name/croissant", ({ params }) =>
    HttpResponse.json({
      "@context": { "@vocab": "https://schema.org/", cr: "http://mlcommons.org/croissant/" },
      "@type": "cr:Dataset",
      name: `${String(params.ns)}/${String(params.name)}`,
      license: "cc-by-4.0",
      distribution: [{ "@type": "cr:FileObject", name: "data/train.csv" }],
    }),
  ),
  http.get("*/api/datasets/:ns/:name", ({ params }) => {
    const key = `${String(params.ns)}/${String(params.name)}`;
    const info = datasetInfo[key];
    return info ? HttpResponse.json(info) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.get("*/datasets/:ns/:name/resolve/:rev/*", ({ request }) => {
    const url = new URL(request.url);
    const match = /\/datasets\/([^/]+)\/([^/]+)\/resolve\/[^/]+\/(.+)$/.exec(url.pathname);
    const key = match ? `${decodeURIComponent(match[1])}/${decodeURIComponent(match[2])}/${decodeURIComponent(match[3])}` : "";
    const text = state.text[key];
    return text !== undefined ? HttpResponse.text(text) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.get("*/datasets-server/splits", ({ request }) => {
    const dataset = new URL(request.url).searchParams.get("dataset") ?? "";
    return HttpResponse.json({ splits: splitDefs.filter((s) => s.dataset === dataset) });
  }),
  http.get("*/datasets-server/info", ({ request }) => {
    const url = new URL(request.url);
    const dataset = url.searchParams.get("dataset") ?? "";
    const split = url.searchParams.get("split") ?? "train";
    const rows = rowData[split] ?? [];
    return HttpResponse.json({
      dataset_info: {
        dataset,
        config: "default",
        splits: splitDefs.filter((s) => s.dataset === dataset),
        features,
        pending: [],
        failed: [],
        partial: false,
        num_rows: rows.length,
      },
    });
  }),
  http.get("*/datasets-server/first-rows", ({ request }) => {
    const url = new URL(request.url);
    const split = url.searchParams.get("split") ?? "train";
    const length = Number(url.searchParams.get("length") ?? 100);
    return HttpResponse.json({ ...rowsPayload(split, 0, length, rowData[split] ?? []), dataset: url.searchParams.get("dataset") });
  }),
  http.get("*/datasets-server/rows", ({ request }) => {
    const url = new URL(request.url);
    const split = url.searchParams.get("split") ?? "train";
    const offset = Number(url.searchParams.get("offset") ?? 0);
    const length = Number(url.searchParams.get("length") ?? 25);
    return HttpResponse.json({ ...rowsPayload(split, offset, length, rowData[split] ?? []), dataset: url.searchParams.get("dataset") });
  }),
  http.get("*/datasets-server/search", ({ request }) => {
    const url = new URL(request.url);
    const split = url.searchParams.get("split") ?? "train";
    const q = (url.searchParams.get("query") ?? "").toLowerCase();
    const offset = Number(url.searchParams.get("offset") ?? 0);
    const length = Number(url.searchParams.get("length") ?? 25);
    const rows = (rowData[split] ?? []).filter((r) => JSON.stringify(r).toLowerCase().includes(q));
    return HttpResponse.json(rowsPayload(split, offset, length, rows));
  }),
  http.get("*/datasets-server/filter", ({ request }) => {
    const url = new URL(request.url);
    const split = url.searchParams.get("split") ?? "train";
    const offset = Number(url.searchParams.get("offset") ?? 0);
    const length = Number(url.searchParams.get("length") ?? 25);
    const rows = filterRows(url.searchParams.get("where") ?? "", rowData[split] ?? []);
    return HttpResponse.json(rowsPayload(split, offset, length, rows));
  }),
  http.get("*/datasets-server/statistics", () =>
    HttpResponse.json({
      statistics: [
        { column_name: "text", column_type: "Value('string')", column_statistics: { nan_count: 0, null_count: 0, min: null, max: null, mean: null, std: null, num_unique: 120 }, column_histogram: null },
        { column_name: "label", column_type: "Value('string')", column_statistics: { nan_count: 0, null_count: 0, min: null, max: null, mean: null, std: null, num_unique: 3 }, column_histogram: null },
        { column_name: "rating", column_type: "Value('int64')", column_statistics: { nan_count: 0, null_count: 0, min: 1, max: 5, mean: 3, std: null, num_unique: 5 }, column_histogram: null },
      ],
    }),
  ),

  http.get("*/api/collections", ({ request }) => {
    const owner = new URL(request.url).searchParams.get("owner");
    return HttpResponse.json({ items: state.collections.filter((c) => !owner || c.owner === owner), next_cursor: null });
  }),
  http.post("*/api/collections", async ({ request }) => {
    const body = (await request.json()) as { title: string; description?: string; private?: boolean; namespace?: string };
    const slug = body.title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || `collection-${state.collections.length + 1}`;
    const owner = body.namespace ?? "admin";
    const created: Collection = {
      id: `${owner}/${slug}`,
      slug,
      owner,
      title: body.title,
      description: body.description ?? "",
      private: body.private ?? false,
      items: [],
      created: new Date().toISOString(),
      updated: new Date().toISOString(),
    };
    state.collections.push(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.get("*/api/collections/:owner/:slug", ({ params }) => {
    const c = state.collections.find((x) => x.owner === params.owner && x.slug === params.slug);
    return c ? HttpResponse.json(c) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.patch("*/api/collections/:owner/:slug", async ({ params, request }) => {
    const c = state.collections.find((x) => x.owner === params.owner && x.slug === params.slug);
    if (!c) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    Object.assign(c, await request.json(), { updated: new Date().toISOString() });
    return HttpResponse.json(c);
  }),
  http.delete("*/api/collections/:owner/:slug", ({ params }) => {
    state.collections = state.collections.filter((x) => !(x.owner === params.owner && x.slug === params.slug));
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/api/collections/:owner/:slug/items", async ({ params, request }) => {
    const c = state.collections.find((x) => x.owner === params.owner && x.slug === params.slug);
    if (!c) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const body = (await request.json()) as { item_id: string; item_type: string; note?: string };
    const item = {
      id: crypto.randomUUID(),
      uuid: crypto.randomUUID(),
      type: body.item_type,
      item_type: body.item_type,
      item_id: body.item_id,
      note: body.note ?? "",
      position: c.items.length,
      created: new Date().toISOString(),
    };
    c.items.push(item);
    c.updated = new Date().toISOString();
    return HttpResponse.json(c);
  }),
  http.patch("*/api/collections/:owner/:slug/items/:id", async ({ params, request }) => {
    const c = state.collections.find((x) => x.owner === params.owner && x.slug === params.slug);
    if (!c) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const patch = (await request.json()) as { note?: string };
    const item = c.items.find((x) => x.id === params.id);
    if (item && patch.note !== undefined) item.note = patch.note;
    return HttpResponse.json(c);
  }),
  http.delete("*/api/collections/:owner/:slug/items/:id", ({ params }) => {
    const c = state.collections.find((x) => x.owner === params.owner && x.slug === params.slug);
    if (!c) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    c.items = c.items.filter((x) => x.id !== params.id);
    return HttpResponse.json(c);
  }),

  http.get("*/api/models/:ns/:name/likers", () => HttpResponse.json({ likers: ["alice", "bob"], count: 2 })),
  http.post("*/api/models/:ns/:name/like", () => HttpResponse.json({ liked: true })),
  http.delete("*/api/models/:ns/:name/like", () => HttpResponse.json({ liked: false })),
  http.get("*/api/datasets/:ns/:name/likers", () => HttpResponse.json({ likers: ["carol"], count: 1 })),
  http.post("*/api/datasets/:ns/:name/like", () => HttpResponse.json({ liked: true })),
  http.delete("*/api/datasets/:ns/:name/like", () => HttpResponse.json({ liked: false })),

  http.get("*/api/models/:ns/:name/discussions", ({ params }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    return HttpResponse.json({ discussions: state.discussions.filter((d) => d.repo === repo) });
  }),
  http.post("*/api/models/:ns/:name/discussions", async ({ params, request }) => {
    const body = (await request.json()) as { title: string; description?: string; is_pull_request?: boolean };
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const num = state.discussions.filter((d) => d.repo === repo).length + 1;
    const created = {
      num,
      title: body.title,
      status: "open" as const,
      is_pull_request: body.is_pull_request ?? false,
      author: "admin",
      created: new Date().toISOString(),
      updated: new Date().toISOString(),
      comments: [],
      events: [{ id: crypto.randomUUID(), author: "admin", body: body.description ?? "", created: new Date().toISOString() }],
      merged: false,
      repo,
    };
    state.discussions.push(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.get("*/api/models/:ns/:name/discussions/:num", ({ params }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    return d ? HttpResponse.json(d) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.patch("*/api/models/:ns/:name/discussions/:num", async ({ params, request }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    if (!d) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    Object.assign(d, await request.json());
    return HttpResponse.json(d);
  }),
  http.post("*/api/models/:ns/:name/discussions/:num/comment", async ({ params, request }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    if (!d) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const body = (await request.json()) as { comment?: string };
    d.comments.push({ id: crypto.randomUUID(), author: "admin", body: body.comment ?? "", created: new Date().toISOString() });
    return HttpResponse.json(d);
  }),
  http.post("*/api/models/:ns/:name/discussions/:num/status", async ({ params, request }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    if (!d) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const body = (await request.json()) as { status: "open" | "closed" };
    d.status = body.status;
    return HttpResponse.json(d);
  }),
  http.post("*/api/models/:ns/:name/discussions/:num/merge", ({ params }) => {
    const repo = `${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    if (!d) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    d.merged = true;
    d.status = "closed";
    return HttpResponse.json(d);
  }),
  http.get("*/api/datasets/:ns/:name/discussions", ({ params }) => {
    const repo = `dataset:${String(params.ns)}/${String(params.name)}`;
    return HttpResponse.json({ discussions: state.discussions.filter((d) => d.repo === repo) });
  }),
  http.post("*/api/datasets/:ns/:name/discussions", async ({ params, request }) => {
    const body = (await request.json()) as { title: string; description?: string; is_pull_request?: boolean };
    const repo = `dataset:${String(params.ns)}/${String(params.name)}`;
    const num = state.discussions.filter((d) => d.repo === repo).length + 1;
    const created = {
      num,
      title: body.title,
      status: "open" as const,
      is_pull_request: body.is_pull_request ?? false,
      author: "admin",
      created: new Date().toISOString(),
      updated: new Date().toISOString(),
      comments: [],
      events: [{ id: crypto.randomUUID(), author: "admin", body: body.description ?? "", created: new Date().toISOString() }],
      merged: false,
      repo,
    };
    state.discussions.push(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.get("*/api/datasets/:ns/:name/discussions/:num", ({ params }) => {
    const repo = `dataset:${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    return d ? HttpResponse.json(d) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.post("*/api/datasets/:ns/:name/discussions/:num/comment", async ({ params, request }) => {
    const repo = `dataset:${String(params.ns)}/${String(params.name)}`;
    const d = state.discussions.find((x) => x.repo === repo && x.num === Number(params.num));
    if (!d) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const body = (await request.json()) as { comment?: string };
    d.comments.push({ id: crypto.randomUUID(), author: "admin", body: body.comment ?? "", created: new Date().toISOString() });
    return HttpResponse.json(d);
  }),

  http.get("*/api/hub/access-requests", () => HttpResponse.json({ items: state.access })),
  http.get("*/api/hub/repos/:rtype/:ns/:name/access-requests", ({ params }) =>
    HttpResponse.json({ items: state.access.filter((a) => a.repo_type === params.rtype && a.ns === params.ns && a.name === params.name) }),
  ),
  http.post("*/api/hub/repos/:rtype/:ns/:name/access-requests", async ({ params, request }) => {
    const body = await request.json();
    const created: AccessRequest = {
      id: crypto.randomUUID(),
      repo: `${String(params.rtype)}/${String(params.ns)}/${String(params.name)}`,
      repo_type: String(params.rtype),
      ns: String(params.ns),
      name: String(params.name),
      user: "admin",
      state: "pending",
      fields: body,
      created: new Date().toISOString(),
    };
    state.access.push(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.patch("*/api/hub/repos/:rtype/:ns/:name/access-requests/:id", async ({ params, request }) => {
    const req = state.access.find((a) => a.id === params.id);
    if (!req) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    const body = (await request.json()) as { state?: "approved" | "rejected" };
    if (body.state) req.state = body.state;
    req.decided_by = "admin";
    req.decided_at = new Date().toISOString();
    return HttpResponse.json(req);
  }),

  http.get("*/api/v1/me/ollama-keys", () => HttpResponse.json({ keys: state.keys })),
  http.post("*/api/v1/me/ollama-keys", async ({ request }) => {
    const body = (await request.json()) as { name?: string; public_key: string };
    const created: OllamaKey = {
      id: crypto.randomUUID(),
      name: body.name ?? "ollama",
      public_key: body.public_key,
      created: new Date().toISOString(),
    };
    state.keys.push(created);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.delete("*/api/v1/me/ollama-keys/:id", ({ params }) => {
    state.keys = state.keys.filter((k) => k.id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }),

  http.get("*/api/hub/upstreams", () =>
    HttpResponse.json([{ id: "huggingface", name: "Hugging Face", kind: "huggingface", endpoint: "https://huggingface.co", enabled: true }]),
  ),
  http.get("*/api/hub/discover/models", () =>
    HttpResponse.json({
      items: [
        {
          id: "meta-llama/Llama-3.2-3B-Instruct-GGUF",
          author: "meta-llama",
          downloads: 1_820_000,
          likes: 2400,
          lastModified: now,
          pipeline_tag: "text-generation",
          tags: ["llama", "gguf", "chat"],
          in_arsenal: false,
          arsenal_state: "not_in_arsenal",
        },
        {
          id: "acme/tiny-llama",
          author: "acme",
          downloads: 1240,
          likes: 42,
          lastModified: now,
          pipeline_tag: "text-generation",
          tags: ["llama", "dutch"],
          in_arsenal: true,
          arsenal_state: "in_arsenal",
        },
      ],
      next_cursor: null,
    }),
  ),
  http.get("*/api/hub/discover/datasets", () =>
    HttpResponse.json({
      items: [
        {
          id: "acme/dutch-reviews",
          author: "acme",
          downloads: 540,
          likes: 18,
          lastModified: now,
          tags: ["nl", "reviews"],
          in_arsenal: true,
          arsenal_state: "in_arsenal",
        },
        {
          id: "bigscience/xP3",
          author: "bigscience",
          downloads: 120_000,
          likes: 900,
          lastModified: now,
          tags: ["multilingual"],
          in_arsenal: false,
          arsenal_state: "not_in_arsenal",
        },
      ],
      next_cursor: null,
    }),
  ),
  http.get("*/api/hub/discover/models/:ns/:name", ({ params }) => {
    const id = `${String(params.ns)}/${String(params.name)}`;
    const inArsenal = id === "acme/tiny-llama";
    return HttpResponse.json({
      id,
      author: String(params.ns),
      downloads: inArsenal ? 1240 : 1_820_000,
      likes: inArsenal ? 42 : 2400,
      lastModified: now,
      pipeline_tag: "text-generation",
      tags: ["llama", "gguf"],
      in_arsenal: inArsenal,
      arsenal_state: inArsenal ? "in_arsenal" : "not_in_arsenal",
      repo_type: "model",
      siblings: [{ rfilename: "model-Q4_K_M.gguf", size: 1_900_000_000 }],
    });
  }),
  http.get("*/api/hub/discover/datasets/:ns/:name", ({ params }) => {
    const id = `${String(params.ns)}/${String(params.name)}`;
    const inArsenal = id === "acme/dutch-reviews";
    return HttpResponse.json({
      id,
      author: String(params.ns),
      downloads: inArsenal ? 540 : 120_000,
      likes: inArsenal ? 18 : 900,
      lastModified: now,
      tags: ["nl", "reviews"],
      in_arsenal: inArsenal,
      arsenal_state: inArsenal ? "in_arsenal" : "not_in_arsenal",
      repo_type: "dataset",
      siblings: [{ rfilename: "data/train.csv", size: 182_000 }],
    });
  }),

  http.get("*/api/hub/imports", () => HttpResponse.json({ items: state.importJobs, next_cursor: null })),
  http.get("*/api/hub/imports/:id", ({ params }) => {
    const job = state.importJobs.find((j) => j.id === params.id);
    return job ? HttpResponse.json(job) : HttpResponse.json({ error: "Not found" }, { status: 404 });
  }),
  http.post("*/api/hub/imports/:id/cancel", ({ params }) => {
    const job = state.importJobs.find((j) => j.id === params.id);
    if (!job) return HttpResponse.json({ error: "Not found" }, { status: 404 });
    job.state = "cancelled";
    job.phase = "cancelled";
    return HttpResponse.json(job);
  }),
  http.post("*/api/hub/imports/s3/preview", async ({ request }) => {
    const body = (await request.json()) as { s3_url?: string; endpoint?: string; region?: string };
    const s3Url =
      body.s3_url || "s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/";
    const rest = s3Url.replace(/^s3:\/\//, "");
    const [bucket = "", ...prefixParts] = rest.split("/");
    const prefix = prefixParts.join("/").replace(/\/$/, "");
    const segs = prefix.split("/").filter(Boolean);
    const revIdx = segs.findIndex((x) => /^[0-9a-f]{40}$/.test(x));
    const ns = revIdx >= 2 ? segs[revIdx - 2] : segs[segs.length - 2] ?? null;
    const name = revIdx >= 2 ? segs[revIdx - 1] : segs[segs.length - 1] ?? null;
    const revision = revIdx >= 0 ? segs[revIdx] : null;
    const files = [
      { path: "config.json", size: 1_100, lfs: false },
      { path: "README.md", size: 4_800, lfs: false },
      { path: "model-00001-of-00002.safetensors", size: 24_000_000_000, lfs: true },
      { path: "model-00002-of-00002.safetensors", size: 22_000_000_000, lfs: true },
    ];
    return HttpResponse.json({
      kind: "s3",
      s3_url: `s3://${bucket}/${prefix}`,
      endpoint: body.endpoint ?? "http://10.10.0.7:7480",
      bucket,
      prefix,
      region: body.region ?? "us-east-1",
      total_files: 91,
      total_bytes: 510_300_000_000,
      files,
      truncated: true,
      suggestions: { namespace: ns, name, revision },
    });
  }),
  http.post("*/api/hub/imports/hf/preview", async ({ request }) => {
    const body = (await request.json()) as { url?: string };
    const raw = body.url ?? "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214";
    const cleaned = raw.replace(/^https?:\/\/huggingface\.co\//, "").replace(/^datasets\//, "").replace(/\/$/, "");
    const [ns = "deepseek-ai", name = "DeepSeek-V4.1-Flash-1214"] = cleaned.split("/");
    return HttpResponse.json({
      kind: "huggingface",
      repo_type: raw.includes("/datasets/") ? "dataset" : "model",
      repo_id: `${ns}/${name}`,
      namespace: ns,
      name,
      revision: "main",
      sha: commit,
      description: "DeepSeek V4.1 Flash model preview",
      license: "mit",
      task: "text-generation",
      library: "transformers",
      tags: ["deepseek", "flash", "chat"],
      private: false,
      gated: false,
      total_files: 91,
      total_bytes: 510_300_000_000,
      files: [
        { path: "config.json", size: 1_100, lfs: false },
        { path: "tokenizer.json", size: 9_000_000, lfs: false },
        { path: "model-00001-of-00049.safetensors", size: 10_400_000_000, lfs: true },
      ],
      truncated: true,
      source_url: raw.startsWith("http") ? raw : `https://huggingface.co/${raw}`,
      suggestions: { namespace: ns, name, revision: "main" },
    });
  }),
  http.post("*/api/hub/imports/s3", async ({ request }) => {
    const body = (await request.json()) as { s3_url?: string; namespace?: string; name?: string; repo_type?: "model" | "dataset" };
    const url = body.s3_url ?? "s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/";
    const job: ImportJob = {
      id: `imp-${state.importJobs.length + 1}`,
      kind: "s3",
      state: "running",
      phase: "listing",
      url,
      repo_type: body.repo_type ?? "model",
      namespace: body.namespace ?? "OpenUncensored",
      name: body.name ?? "DeepSeek-V4.1-Flash-1214-Uncensored",
      revision: "fd9ada7b1790658c30f1b930e5bcff3ca2d0a409",
      total_files: 91,
      completed_files: 0,
      bytes_total: 510_300_000_000,
      bytes_done: 0,
      current_path: "config.json",
      error: null,
      result: null,
      actor: "admin",
      created: new Date().toISOString(),
      updated: new Date().toISOString(),
      started: new Date().toISOString(),
      finished: null,
    };
    state.importJobs.unshift(job);
    return HttpResponse.json(job, { status: 202 });
  }),
  http.post("*/api/hub/imports/hf", async ({ request }) => {
    const body = (await request.json()) as { url?: string; namespace?: string; name?: string; repo_type?: "model" | "dataset" };
    const raw = body.url ?? "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214";
    const cleaned = raw.replace(/^https?:\/\/huggingface\.co\//, "").replace(/^datasets\//, "");
    const [ns = "deepseek-ai", name = "DeepSeek-V4.1-Flash-1214"] = cleaned.split("/");
    const job: ImportJob = {
      id: `imp-${state.importJobs.length + 1}`,
      kind: "huggingface",
      state: "running",
      phase: "listing",
      url: raw,
      repo_type: body.repo_type ?? "model",
      namespace: body.namespace ?? ns,
      name: body.name ?? name,
      revision: "main",
      total_files: 91,
      completed_files: 0,
      bytes_total: 510_300_000_000,
      bytes_done: 0,
      current_path: "config.json",
      error: null,
      result: null,
      actor: "admin",
      created: new Date().toISOString(),
      updated: new Date().toISOString(),
      started: new Date().toISOString(),
      finished: null,
    };
    state.importJobs.unshift(job);
    return HttpResponse.json(job, { status: 202 });
  }),
];
