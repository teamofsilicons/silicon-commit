/**
 * A plain link that looks like a button, for the public pages (server-rendered, no client router): Silicon UI's
 * ButtonLink, which needs no script, with this site's squircle.
 *
 *   <Action href="/docs">Read the docs</Action>
 *   <Action href="/docs/apps/start/publish" variant="secondary">Publish an app</Action>
 */
import { ButtonLink, type ButtonLinkProps } from "@teamofsilicons/silicon-ui/button-link";

export type ActionProps = Omit<ButtonLinkProps, "as">;

export function Action(props: ActionProps) {
  return <ButtonLink {...props} data-sq="surface" />;
}
