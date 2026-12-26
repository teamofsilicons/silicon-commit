/**
 * A link that looks like a button: navigation goes through a link, never a button with a router push. It is Silicon UI's
 * ButtonLink with this app's router, so its variants, sizes and look are <Button>'s; data-sq gives it the squircle.
 *
 *   <ButtonLink href={paths.signIn} size="lg">Sign in</ButtonLink>
 *   <ButtonLink href="https://apps.teamofsilicons.com" variant="secondary" external>Make an app</ButtonLink>
 */
import Link from "next/link";
import { ButtonLink as SiliconButtonLink, type ButtonLinkProps as SiliconButtonLinkProps } from "@teamofsilicons/silicon-ui/button-link";

export interface ButtonLinkProps extends Omit<SiliconButtonLinkProps, "as"> {
  /** A plain <a> for other sites (no client-side navigation, no prefetch). */
  external?: boolean;
}

export function ButtonLink({ external, ...rest }: ButtonLinkProps) {
  return <SiliconButtonLink {...rest} as={external ? undefined : Link} data-sq="surface" />;
}
