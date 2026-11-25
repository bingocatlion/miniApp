/** List workspace crates that declare the Redis SDK outside its infrastructure owner. */
export function redisDependencyViolations(metadata) {
  const members = new Set(metadata.workspace_members);
  return metadata.packages
    .filter((pkg) => members.has(pkg.id) && pkg.name !== 'mp-infra')
    .flatMap((pkg) => pkg.dependencies
      .filter((dependency) => dependency.name === 'redis')
      .map((dependency) => {
        const name = dependency.rename ? `redis as ${dependency.rename}` : 'redis';
        const target = dependency.target ? `, target ${dependency.target}` : '';
        return `${pkg.name} directly depends on ${name} (${dependency.kind ?? 'normal'}${target})`;
      }))
    .sort();
}
