/**
 * Asks for many things in one call. A page shows a name in many places, and each place asks for its own: ids wanted
 * within the same moment go out together, at most 100 in one call.
 *
 *   const person = together<Person>((ids) => api.post("/v1/people/resolve", { ids }));
 *   const ada = await person("c:ada");
 */
import { ApiError } from "../errors";

export type Together<T> = { people: Record<string, T>; not_found: string[] };
type Batch<T> = { ids: Set<string>; answer: Promise<Together<T>> };

const MOST_IDS = 100;
const A_MOMENT = 10; // milliseconds

export function together<T>(ask: (ids: string[]) => Promise<Together<T>>): (id: string) => Promise<T> {
  let open: Batch<T> | null = null;
  const start = (): Batch<T> => {
    const ids = new Set<string>();
    const batch: Batch<T> = {
      ids,
      answer: new Promise((resolve) => setTimeout(resolve, A_MOMENT)).then(() => {
        if (open === batch) open = null;
        return ask([...ids]);
      }),
    };
    return batch;
  };
  return async (id) => {
    if (!open || (open.ids.size >= MOST_IDS && !open.ids.has(id))) open = start();
    open.ids.add(id);
    const { people } = await open.answer;
    const person = Object.hasOwn(people, id) ? people[id] : undefined;
    if (!person) throw new ApiError({ status: 404, code: "not_found", message: `Nobody with the ID ${id} can be shown.` });
    return person;
  };
}
