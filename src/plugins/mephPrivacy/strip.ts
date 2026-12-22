/*
 * Vencord, a Discord client mod
 * Copyright (c) 2026 Vendicated and contributors
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

import { cleanPhoto } from "./core";

/** Photos and videos we know can hold a location but can't clean */
const HOPELESS = /^video\/(mp4|quicktime|3gpp)$|^image\/(hei[cf]|tiff|avif)/;

/** "failed": may still hold hidden info like a location. null: nothing to remove. */
export async function stripFile(file: File): Promise<File | "failed" | null> {
    if (HOPELESS.test(file.type) || /\.(hei[cf]|mov|3gp|tiff?)$/i.test(file.name)) return "failed";
    if (!/^image\/(jpeg|png|webp)$/.test(file.type)) return null;
    const clean = cleanPhoto(new Uint8Array(await file.arrayBuffer()));
    if (!clean) return "failed";
    return clean.removed ? new File([clean.bytes as BlobPart], file.name, { type: file.type, lastModified: Date.now() }) : null;
}
