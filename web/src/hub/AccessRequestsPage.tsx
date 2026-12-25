import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, RefreshCw, ShieldCheck, X } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent } from "@indentia/ui/primitives/card";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Tabs, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { hub, type AccessRequest } from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtDate } from "./shared";

export function AccessRequestsPage() {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [filter, setFilter] = useState<"pending" | "all">("pending");
  const query = useQuery({ queryKey: ["hub-access-all"], queryFn: () => hub.access.listAll(), retry: false });
  const decide = useMutation({
    mutationFn: ({ r, state }: { r: AccessRequest; state: "approved" | "rejected" }) =>
      hub.access.decide(r.repo_type === "dataset" ? "dataset" : "model", r.ns, r.name, r.id, state),
    onSuccess: () => void client.invalidateQueries({ queryKey: ["hub-access-all"] }),
  });
  const items = (query.data?.items ?? []).filter((r) => filter === "all" || r.state === "pending");
  const pending = (query.data?.items ?? []).filter((r) => r.state === "pending").length;
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<ShieldCheck />}
        title={nl ? "Toegangsaanvragen" : "Access requests"}
        description={
          nl
            ? "Beoordeel aanvragen voor gated modellen en datasets."
            : "Review access requests for gated models and datasets."
        }
        actions={
          <>
            <Tabs value={filter} onValueChange={(v) => setFilter(v as typeof filter)}>
              <TabsList>
                <TabsTrigger value="pending">
                  {nl ? "Openstaand" : "Pending"} <span className="ml-1 text-xs opacity-70">{pending}</span>
                </TabsTrigger>
                <TabsTrigger value="all">{nl ? "Alle" : "All"}</TabsTrigger>
              </TabsList>
            </Tabs>
            <Button variant="outline" size="sm" onClick={() => void query.refetch()} disabled={query.isFetching}>
              <RefreshCw size={15} className={query.isFetching ? "animate-spin" : ""} />
            </Button>
          </>
        }
      />
      {query.isError ? (
        <ErrorState error={query.error} onRetry={() => void query.refetch()} />
      ) : query.isPending ? (
        <Loading />
      ) : (
        <Card>
          <CardContent className="p-0 overflow-x-auto">
            {items.length === 0 ? (
              <div className="py-12 text-center text-sm text-muted-foreground">
                {nl ? "Geen toegangsaanvragen." : "No access requests."}
              </div>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{nl ? "Gebruiker" : "User"}</TableHead>
                    <TableHead>{nl ? "Repository" : "Repository"}</TableHead>
                    <TableHead>{nl ? "Bericht" : "Message"}</TableHead>
                    <TableHead>{nl ? "Aangevraagd" : "Requested"}</TableHead>
                    <TableHead>{nl ? "Status" : "Status"}</TableHead>
                    <TableHead className="w-40" />
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {items.map((r) => {
                    const message =
                      typeof r.fields === "object" && r.fields && "message" in r.fields
                        ? String((r.fields as { message?: unknown }).message ?? "")
                        : "";
                    return (
                      <TableRow key={r.id}>
                        <TableCell className="font-medium">{r.user}</TableCell>
                        <TableCell>
                          <Link
                            className="font-mono text-xs hover:text-primary"
                            to={`/${r.repo_type === "dataset" ? "datasets" : "models"}/${encodeURIComponent(r.ns)}/${encodeURIComponent(r.name)}`}
                          >
                            {r.repo_type === "dataset" ? "datasets" : "models"}/{r.ns}/{r.name}
                          </Link>
                        </TableCell>
                        <TableCell className="text-sm text-muted-foreground max-w-md truncate">{message}</TableCell>
                        <TableCell className="text-sm">{fmtDate(r.created)}</TableCell>
                        <TableCell>
                          <Badge variant={r.state === "approved" ? "success" : r.state === "rejected" ? "destructive" : "warning"}>{r.state}</Badge>
                        </TableCell>
                        <TableCell className="text-right">
                          {r.state === "pending" ? (
                            <div className="flex justify-end gap-1.5">
                              <Button size="xs" variant="outline" onClick={() => decide.mutate({ r, state: "approved" })} disabled={decide.isPending}>
                                <Check size={13} /> {nl ? "Goedkeuren" : "Approve"}
                              </Button>
                              <Button size="xs" variant="ghost" onClick={() => decide.mutate({ r, state: "rejected" })} disabled={decide.isPending}>
                                <X size={13} /> {nl ? "Afwijzen" : "Reject"}
                              </Button>
                            </div>
                          ) : (
                            <span className="text-xs text-muted-foreground">{r.decided_by ?? ""}</span>
                          )}
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            )}
          </CardContent>
        </Card>
      )}
    </section>
  );
}
