"use client";

/**
 * A page crashed while rendering: say so plainly, keep the digest for a report, and offer to try again. No motion
 * library: this boundary is part of every page's script, the public pages included. So "Try again" is not Silicon UI's
 * Button, which loads Motion, but its ButtonLink (the same look, plain CSS) drawing a <button>.
 */
import { useEffect, type MouseEventHandler, type ReactNode } from "react";
import { RotateCcw } from "lucide-react";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { Problem } from "@/components/foundation/feedback/problem";

/** What ButtonLink draws in place of its <a>: a real button, because it goes nowhere (its href is left out). */
function PlainButton({ className, onClick, children }: { className?: string; onClick?: MouseEventHandler<HTMLElement>; children?: ReactNode }) {
  return <button type="button" data-sq="surface" className={className} onClick={onClick}>{children}</button>;
}

export default function ErrorPage({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  useEffect(() => {
    console.error(error);
  }, [error]);
  return (
    <main id="main">
      <Problem
        icon={<RotateCcw strokeWidth={1.5} />}
        title="This page stopped working"
        reference={error.digest}
        actions={
          <>
            <ButtonLink as={PlainButton} href="" variant="secondary" onClick={reset}>Try again</ButtonLink>
            <ButtonLink href="/" variant="ghost" data-sq="surface">Go to the home page</ButtonLink>
          </>
        }
      >
        <p>Something in the page failed{error.digest ? "" : `: ${error.message || "an unexpected error"}`}. Try again; if it keeps happening, quote the reference below when you report it.</p>
      </Problem>
    </main>
  );
}
