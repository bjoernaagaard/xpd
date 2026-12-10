'use client';

import { useEffect, useMemo, useState } from 'react';

interface RuleIndexItem {
  id: string;
  pack: string;
  packTitle: string;
  group: string;
  severity: string;
  fix: string;
  summary: string;
  href: string;
}

interface GroupSummary {
  name: string;
  packs: string[];
}

export function RuleExplorer() {
  const [rules, setRules] = useState<RuleIndexItem[]>([]);
  const [groups, setGroups] = useState<GroupSummary[]>([]);
  const [group, setGroup] = useState('All');
  const [severity, setSeverity] = useState('All');
  const [fix, setFix] = useState('All');
  const [query, setQuery] = useState('');

  useEffect(() => {
    fetch('/data/rules-index.json')
      .then((r) => r.json())
      .then((d) => {
        setRules(d.rules ?? []);
        setGroups(d.groups ?? []);
      })
      .catch(() => {
        setRules([]);
        setGroups([]);
      });
  }, []);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return rules.filter((r) => {
      if (group !== 'All' && r.group !== group) return false;
      if (severity !== 'All' && r.severity !== severity) return false;
      if (fix !== 'All' && r.fix !== fix) return false;
      if (
        q &&
        !r.id.toLowerCase().includes(q) &&
        !r.summary.toLowerCase().includes(q) &&
        !r.packTitle.toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [rules, group, severity, fix, query]);

  return (
    <div className="not-prose my-6 space-y-4">
      <div className="grid gap-3 md:grid-cols-2 lg:grid-cols-3">
        {groups.map((g) => (
          <button
            key={g.name}
            type="button"
            onClick={() => setGroup(group === g.name ? 'All' : g.name)}
            className={
              group === g.name
                ? 'rounded-xl border border-fd-primary bg-fd-primary/10 p-3 text-left transition-colors'
                : 'rounded-xl border border-fd-border bg-fd-card p-3 text-left transition-colors hover:border-fd-primary/50'
            }
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-semibold text-fd-foreground">{g.name}</span>
              <span className="rounded-full bg-fd-muted px-2 py-0.5 font-mono text-[11px] text-fd-muted-foreground">
                {g.packs.length} packs
              </span>
            </div>
            <div className="mt-1.5 font-mono text-[11px] leading-relaxed text-fd-muted-foreground">
              {g.packs.slice(0, 4).join(', ')}
              {g.packs.length > 4 ? ` +${g.packs.length - 4} more` : ''}
            </div>
          </button>
        ))}
      </div>

      <div className="overflow-hidden rounded-xl border border-fd-border bg-fd-card">
        <div className="flex flex-wrap items-center gap-2 border-b border-fd-border bg-fd-muted/40 p-3">
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter rules by ID, pack, or summary..."
            className="min-w-52 flex-1 rounded-lg border border-fd-border bg-fd-background px-3 py-1.5 text-xs text-fd-foreground outline-none focus:border-fd-primary"
          />
          <div className="flex flex-wrap gap-1">
            {['All', 'error', 'warning', 'info', 'hint'].map((sev) => (
              <button
                key={sev}
                type="button"
                onClick={() => setSeverity(sev)}
                className={
                  severity === sev
                    ? 'rounded-md bg-fd-primary px-2.5 py-1 font-mono text-xs font-semibold text-fd-primary-foreground'
                    : 'rounded-md border border-fd-border bg-fd-background px-2.5 py-1 font-mono text-xs text-fd-muted-foreground hover:text-fd-foreground'
                }
              >
                {sev}
              </button>
            ))}
          </div>
          <select
            aria-label="Filter by remediation"
            value={fix}
            onChange={(e) => setFix(e.target.value)}
            className="rounded-md border border-fd-border bg-fd-background px-2 py-1 font-mono text-xs text-fd-foreground"
          >
            <option value="All">all fixes</option>
            <option value="safe">safe</option>
            <option value="unsafe">unsafe</option>
            <option value="plan">plan</option>
            <option value="none">none</option>
          </select>
        </div>
        <div className="border-b border-fd-border px-4 py-2 font-mono text-[11px] text-fd-muted-foreground">
          Showing {filtered.length} of {rules.length} rules
        </div>
        <div className="max-h-[440px] divide-y divide-fd-border overflow-y-auto">
          {filtered.slice(0, 80).map((rule) => (
            <a
              key={rule.id}
              href={rule.href}
              className="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 text-xs transition-colors hover:bg-fd-muted/40"
            >
              <div className="min-w-0 flex-1">
                <div className="font-mono font-semibold text-fd-foreground">{rule.id}</div>
                <div className="text-fd-muted-foreground">{rule.summary}</div>
              </div>
              <div className="flex items-center gap-1.5 font-mono">
                <span
                  className={
                    rule.severity === 'error'
                      ? 'rounded bg-red-500/15 px-2 py-0.5 text-[11px] text-red-700 dark:text-red-300'
                      : rule.severity === 'warning'
                        ? 'rounded bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-800 dark:text-amber-200'
                        : 'rounded bg-blue-500/15 px-2 py-0.5 text-[11px] text-blue-700 dark:text-blue-300'
                  }
                >
                  {rule.severity}
                </span>
                <span className="rounded bg-fd-muted px-2 py-0.5 text-[11px] text-fd-muted-foreground">
                  fix: {rule.fix}
                </span>
              </div>
            </a>
          ))}
          {filtered.length > 80 ? (
            <div className="px-4 py-2.5 text-center font-mono text-[11px] text-fd-muted-foreground">
              Refine filters to view remaining {filtered.length - 80} rules
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
