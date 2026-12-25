import { request, requestRaw } from "./http";

const robots = "/api/v2.0/robots";
const pageSize = 20;

type Project = { name: string };
type Grant = { namespace: string; access: { resource: string; action: string }[] };
export type HarborRobot = { id: number; name: string; disable: boolean; permissions: Grant[] };
export type IssuedRobot = { name: string; expires_at: number; secret: string };
export type RobotRequest = { name: string; project: string; push: boolean; days: number };

export const harbor = {
  async projects(signal?: AbortSignal) {
    const names = new Set<string>();
    for (let page = 1; ; page++) {
      const { data, headers } = await requestRaw<Project[]>("/api/v2.0/projects", {
        query: { page, page_size: 100, sort: "name" }, signal,
      });
      for (const project of data) names.add(project.name);
      if (data.length < 100 || page * 100 >= Number(headers.get("x-total-count"))) break;
    }
    return [...names];
  },

  async robots(page: number, signal?: AbortSignal) {
    const { data, headers } = await requestRaw<HarborRobot[]>(robots, {
      query: { page, page_size: pageSize, sort: "-creation_time" }, signal,
    });
    // Only public account fields belong in the query cache.
    const items = data.map(({ id, name, disable, permissions }) => ({ id, name, disable, permissions }));
    return { items, hasNext: page * pageSize < Number(headers.get("x-total-count")) };
  },

  create: ({ name, project, push, days }: RobotRequest) =>
    request<IssuedRobot>(robots, {
      method: "POST",
      body: {
        name, duration: days, level: "project",
        permissions: [{
          kind: "project", namespace: project,
          access: (push ? ["pull", "push"] : ["pull"]).map((action) => ({ resource: "repository", action })),
        }],
      },
    }),

  revoke: (id: number) => request<void>(robots + "/" + encodeURIComponent(id), { method: "DELETE" }),
};
