const onGitHub = /^(?:https?:\/\/)?(?:www\.)?github\.com\/([^/\s?#]+)\/([^/\s?#]+)(?:[/?#]\S*)?$/i;
const ownerAndRepo = /^([a-z\d][a-z\d-]*)\/([\w.-]+)$/i;

export function repoAddress(typed: string): string {
  const text = typed.trim();
  const found = onGitHub.exec(text) ?? ownerAndRepo.exec(text);
  return found ? `https://github.com/${found[1]}/${found[2]}` : text;
}
