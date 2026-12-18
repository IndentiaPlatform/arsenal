/**
 * Users or Groups step of the permission editor (task 5.3): the principals as
 * chips with an add field, then per switched-on resource type a matrix of
 * principals × actions. Ticking an action also ticks what it brings (deploy
 * brings annotate and read, manage brings everything); unticking one also
 * unticks the actions that would bring it back.
 */
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { NameChipsField } from "../components/NameChipsField";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { ACTION_KEYS, TYPE_KEYS } from "./labels";
import { ACTIONS, addPrincipal, enabledTypes, toggleAction, type PermissionDraft, type PrincipalDraft, type PrincipalKind } from "./model";

export function PrincipalsStep({ draft, kind, onChange }: { draft: PermissionDraft; kind: PrincipalKind; onChange: (list: PrincipalDraft[]) => void }) {
  const { t } = useI18n();
  const list = draft[kind];
  const types = enabledTypes(draft);
  const k = kind === "users" ? "user" : "group";
  const setNames = (names: string[]) => {
    const kept = list.filter((p) => names.includes(p.name));
    onChange(names.reduce((acc, n) => addPrincipal(acc, n, types[0]), kept));
  };
  return (
    <div className="flex flex-col gap-4">
      <NameChipsField
        id={`perm-${kind}`}
        label={t(`perms.${k}s` as MessageKey)}
        names={list.map((p) => p.name)}
        onChange={setNames}
        noneText={t(`perms.${k}s.none` as MessageKey)}
        addLabel={t(`perms.${k}.add` as MessageKey)}
        removeLabel={(name) => t(`perms.${k}.remove` as MessageKey, { name })}
        hint={t(`perms.${k}.hint` as MessageKey)}
      />
      {list.length
        ? types.map((type) => (
            <section key={type} aria-label={t("perms.matrix", { type: t(TYPE_KEYS[type]) })} className="overflow-x-auto rounded-md border">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t(TYPE_KEYS[type])}</TableHead>
                    {ACTIONS[type].map((a) => (
                      <TableHead key={a} className="text-center">
                        {t(ACTION_KEYS[a])}
                      </TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {list.map((p) => (
                    <TableRow key={p.name}>
                      <TableHead scope="row" className="font-medium">
                        {p.name}
                      </TableHead>
                      {ACTIONS[type].map((a) => (
                        <TableCell key={a} className="text-center">
                          <Checkbox
                            aria-label={t("perms.matrix.cell", { action: t(ACTION_KEYS[a]), type: t(TYPE_KEYS[type]), name: p.name })}
                            checked={(p.actions[type] ?? []).includes(a)}
                            onCheckedChange={(on) =>
                              onChange(
                                list.map((x) => (x.name === p.name ? { ...x, actions: { ...x.actions, [type]: toggleAction(type, x.actions[type] ?? [], a, on === true) } } : x)),
                              )
                            }
                          />
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </section>
          ))
        : null}
    </div>
  );
}
