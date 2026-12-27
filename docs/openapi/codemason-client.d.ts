// AUTO-GENERATED from crates/codemason-server/src/routes/openapi.rs
// Do not edit by hand. Regenerate with `codemason openapi --client > docs/openapi/codemason-client.d.ts`.

export interface CodemasonClientOptions {
  baseUrl: string;
  token?: string;
  fetch?: typeof fetch;
}

export class CodemasonClient {
  private readonly options: CodemasonClientOptions;

  constructor(options: CodemasonClientOptions) {
    this.options = options;
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    auth = true,
  ): Promise<T> {
    const doFetch = this.options.fetch ?? fetch;
    const headers: Record<string, string> = { Accept: 'application/json' };
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    if (auth && this.options.token) headers['Authorization'] = `Bearer ${this.options.token}`;
    const response = await doFetch(`${this.options.baseUrl}${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (!response.ok) {
      throw new Error(`${method} ${path} failed with ${response.status}`);
    }
    return (await response.json()) as T;
  }

  private static query(params?: Record<string, string | boolean | undefined>): string {
    if (!params) return '';
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
      if (value !== undefined) search.append(key, String(value));
    }
    const text = search.toString();
    return text ? `?${text}` : '';
  }

  /** GET /health - Liveness probe */
  async getHealth(): Promise<unknown> {
    return this.request<unknown>('GET', `/health`, undefined, false);
  }

  /** GET /openapi.json - OpenAPI 3.1 document for this API */
  async getOpenapijson(): Promise<unknown> {
    return this.request<unknown>('GET', `/openapi.json`, undefined, false);
  }

  /** GET /config - Resolved configuration (credentials redacted) */
  async getConfig(): Promise<unknown> {
    return this.request<unknown>('GET', `/config`, undefined, true);
  }

  /** GET /providers - Registered LLM providers and their models */
  async getProviders(): Promise<unknown> {
    return this.request<unknown>('GET', `/providers`, undefined, true);
  }

  /** GET /sessions - List sessions */
  async getSessions(): Promise<unknown> {
    return this.request<unknown>('GET', `/sessions`, undefined, true);
  }

  /** POST /sessions - Create a session for a directory, or in a project (optionally on its own branch worktree) */
  async postSessions(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/sessions`, body, true);
  }

  /** GET /sessions/{id} - Fetch one session */
  async getSessionsId(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/sessions/${encodeURIComponent(id)}`, undefined, true);
  }

  /** DELETE /sessions/{id} - Archive a session */
  async deleteSessionsId(id: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/sessions/${encodeURIComponent(id)}`, undefined, true);
  }

  /** GET /projects - List projects */
  async getProjects(): Promise<unknown> {
    return this.request<unknown>('GET', `/projects`, undefined, true);
  }

  /** POST /projects - Register the project that contains a directory */
  async postProjects(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/projects`, body, true);
  }

  /** GET /projects/{id} - Fetch one project */
  async getProjectsId(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/projects/${encodeURIComponent(id)}`, undefined, true);
  }

  /** DELETE /projects/{id} - Remove a project with no live sessions from the list */
  async deleteProjectsId(id: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/projects/${encodeURIComponent(id)}`, undefined, true);
  }

  /** GET /projects/{id}/sessions - List a project's sessions */
  async getProjectsIdSessions(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/projects/${encodeURIComponent(id)}/sessions`, undefined, true);
  }

  /** GET /sessions/{id}/messages - List a session's messages */
  async getSessionsIdMessages(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/sessions/${encodeURIComponent(id)}/messages`, undefined, true);
  }

  /** POST /sessions/{id}/messages - Send a message and run one agent turn */
  async postSessionsIdMessages(id: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/sessions/${encodeURIComponent(id)}/messages`, body, true);
  }

  /** POST /sessions/{id}/abort - Abort the in-flight turn for a session */
  async postSessionsIdAbort(id: string): Promise<unknown> {
    return this.request<unknown>('POST', `/sessions/${encodeURIComponent(id)}/abort`, undefined, true);
  }

  /** POST /sessions/{id}/permission/{req_id} - Answer a pending permission request */
  async postSessionsIdPermissionReqId(id: string, req_id: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/sessions/${encodeURIComponent(id)}/permission/${encodeURIComponent(req_id)}`, body, true);
  }

  /** GET /sessions/{id}/tasks - List sub-agent tasks for a session */
  async getSessionsIdTasks(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/sessions/${encodeURIComponent(id)}/tasks`, undefined, true);
  }

  /** POST /sessions/{id}/tasks - Spawn a background sub-agent task */
  async postSessionsIdTasks(id: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/sessions/${encodeURIComponent(id)}/tasks`, body, true);
  }

  /** GET /sessions/{id}/tasks/{tid} - Fetch one sub-agent task */
  async getSessionsIdTasksTid(id: string, tid: string): Promise<unknown> {
    return this.request<unknown>('GET', `/sessions/${encodeURIComponent(id)}/tasks/${encodeURIComponent(tid)}`, undefined, true);
  }

  /** DELETE /sessions/{id}/tasks/{tid} - Cancel a sub-agent task */
  async deleteSessionsIdTasksTid(id: string, tid: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/sessions/${encodeURIComponent(id)}/tasks/${encodeURIComponent(tid)}`, undefined, true);
  }

  /** GET /events - Server-sent event stream of runtime events */
  async getEvents(): Promise<unknown> {
    return this.request<unknown>('GET', `/events`, undefined, true);
  }

  /** GET /memory/search - Search stored memories */
  async getMemorySearch(): Promise<unknown> {
    return this.request<unknown>('GET', `/memory/search`, undefined, true);
  }

  /** POST /memory/store - Store a memory */
  async postMemoryStore(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/memory/store`, body, true);
  }

  /** DELETE /memory/{id} - Forget a memory by id */
  async deleteMemoryId(id: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/memory/${encodeURIComponent(id)}`, undefined, true);
  }

  /** GET /memory/visualisation - Memory visualisation dataset */
  async getMemoryVisualisation(): Promise<unknown> {
    return this.request<unknown>('GET', `/memory/visualisation`, undefined, true);
  }

  /** GET /memory/visualisation/graph - Memory knowledge graph */
  async getMemoryVisualisationGraph(): Promise<unknown> {
    return this.request<unknown>('GET', `/memory/visualisation/graph`, undefined, true);
  }

  /** GET /memory/visualisation/tags - Memory tag frequency */
  async getMemoryVisualisationTags(): Promise<unknown> {
    return this.request<unknown>('GET', `/memory/visualisation/tags`, undefined, true);
  }

  /** GET /memory/visualisation/heatmap - Memory activity heatmap */
  async getMemoryVisualisationHeatmap(): Promise<unknown> {
    return this.request<unknown>('GET', `/memory/visualisation/heatmap`, undefined, true);
  }

  /** GET /research/ - List research items */
  async getResearch(query?: { all?: boolean; q?: string }): Promise<unknown> {
    return this.request<unknown>('GET', `/research/${CodemasonClient.query(query)}`, undefined, true);
  }

  /** POST /research/ - Create a research item */
  async postResearch(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/research/`, body, true);
  }

  /** GET /research/{name} - Show one research item */
  async getResearchName(name: string): Promise<unknown> {
    return this.request<unknown>('GET', `/research/${encodeURIComponent(name)}`, undefined, true);
  }

  /** PUT /research/{name} - Update a research item, or turn a report into a tracker */
  async putResearchName(name: string, body?: unknown): Promise<unknown> {
    return this.request<unknown>('PUT', `/research/${encodeURIComponent(name)}`, body, true);
  }

  /** DELETE /research/{name} - Delete a research item */
  async deleteResearchName(name: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/research/${encodeURIComponent(name)}`, undefined, true);
  }

  /** GET /research/{name}/events - Server-sent progress events for a research run */
  async getResearchNameEvents(name: string): Promise<unknown> {
    return this.request<unknown>('GET', `/research/${encodeURIComponent(name)}/events`, undefined, true);
  }

  /** POST /research/{name}/cancel - Stop a research run in progress */
  async postResearchNameCancel(name: string): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/cancel`, undefined, true);
  }

  /** POST /research/{name}/archive - Archive a research item */
  async postResearchNameArchive(name: string): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/archive`, undefined, true);
  }

  /** POST /research/{name}/unarchive - Return an archived research item to the list */
  async postResearchNameUnarchive(name: string): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/unarchive`, undefined, true);
  }

  /** GET /research/{name}/export - Download the newest report as PDF, DOCX, HTML, BibTeX or RIS */
  async getResearchNameExport(name: string, query?: { format?: string; update?: boolean }): Promise<unknown> {
    return this.request<unknown>('GET', `/research/${encodeURIComponent(name)}/export${CodemasonClient.query(query)}`, undefined, true);
  }

  /** POST /research/{name}/ask - Answer a question from a research item's own sources */
  async postResearchNameAsk(name: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/ask`, body, true);
  }

  /** POST /research/{name}/move - Put a research item in a collection, or take it out */
  async postResearchNameMove(name: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/move`, body, true);
  }

  /** GET /research/{name}/table - Fetch a research item's extraction table as JSON or CSV */
  async getResearchNameTable(name: string, query?: { format?: string }): Promise<unknown> {
    return this.request<unknown>('GET', `/research/${encodeURIComponent(name)}/table${CodemasonClient.query(query)}`, undefined, true);
  }

  /** POST /research/{name}/table - Extract a table from a research item's sources */
  async postResearchNameTable(name: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/table`, body, true);
  }

  /** GET /research/_collections - List research collections */
  async getResearchCollections(): Promise<unknown> {
    return this.request<unknown>('GET', `/research/_collections`, undefined, true);
  }

  /** PUT /research/_collections/{collection} - Create or replace a research collection */
  async putResearchCollectionsCollection(collection: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('PUT', `/research/_collections/${encodeURIComponent(collection)}`, body, true);
  }

  /** DELETE /research/_collections/{collection} - Delete a research collection */
  async deleteResearchCollectionsCollection(collection: string): Promise<unknown> {
    return this.request<unknown>('DELETE', `/research/_collections/${encodeURIComponent(collection)}`, undefined, true);
  }

  /** POST /research/{name}/continue - Continue a stopped research run */
  async postResearchNameContinue(name: string, body?: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/research/${encodeURIComponent(name)}/continue`, body, true);
  }

  /** GET /v1/models - OpenAI-compatible model list */
  async getV1Models(): Promise<unknown> {
    return this.request<unknown>('GET', `/v1/models`, undefined, true);
  }

  /** POST /v1/chat/completions - OpenAI-compatible chat completion (stream:false JSON; stream:true SSE) */
  async postV1ChatCompletions(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/v1/chat/completions`, body, true);
  }

  /** POST /orchestrator/start - Start an orchestration job */
  async postOrchestratorStart(body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/orchestrator/start`, body, true);
  }

  /** GET /orchestrator/jobs/{id} - Fetch an orchestration job */
  async getOrchestratorJobsId(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/orchestrator/jobs/${encodeURIComponent(id)}`, undefined, true);
  }

  /** GET /scheduled - List scheduled jobs and their next-due times */
  async getScheduled(): Promise<unknown> {
    return this.request<unknown>('GET', `/scheduled`, undefined, true);
  }

  /** GET /scheduled/runs/{id} - List a scheduled job's runs */
  async getScheduledRunsId(id: string): Promise<unknown> {
    return this.request<unknown>('GET', `/scheduled/runs/${encodeURIComponent(id)}`, undefined, true);
  }

  /** POST /scheduled/{id}/run - Start a manual run of a scheduled job */
  async postScheduledIdRun(id: string): Promise<unknown> {
    return this.request<unknown>('POST', `/scheduled/${encodeURIComponent(id)}/run`, undefined, true);
  }

  /** POST /scheduled/{id}/webhook - Scheduled job webhook */
  async postScheduledIdWebhook(id: string, body: unknown): Promise<unknown> {
    return this.request<unknown>('POST', `/scheduled/${encodeURIComponent(id)}/webhook`, body, false);
  }
}
