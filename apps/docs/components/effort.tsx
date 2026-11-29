interface EffortProps {
  complexity: number;
  clients: string;
  time: string;
}

const MAX_COMPLEXITY = 5;

export function Effort({ complexity, clients, time }: EffortProps) {
  const facts = [
    ['Complexity', `${complexity}/${MAX_COMPLEXITY}`],
    ['Clients', clients],
    ['Time', time],
  ];
  return (
    <dl className="not-prose grid grid-cols-1 gap-4 rounded-xl border bg-fd-card p-4 text-sm sm:grid-cols-3">
      {facts.map(([term, value]) => (
        <div key={term}>
          <dt className="text-fd-muted-foreground">{term}</dt>
          <dd className="mt-1 font-medium">{value}</dd>
        </div>
      ))}
    </dl>
  );
}
