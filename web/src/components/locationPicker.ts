// The value LocationPicker.vue edits, and helpers for the forms that use it
// (the session editor, and a locations admin page). Kept apart from the
// component so that a form can check and convert the value without loading
// the map.
import type { LocationPreset, NewSessionLocation, SessionLocation } from '@pfnext/shared'

// A location being chosen: blank text and no position until it is chosen
export interface PickedLocation {
  name: string
  address: string
  url: string
  latitude: number | null
  longitude: number | null
  // IANA time zone name, found from the position (timezoneAt)
  timezone: string | null
}

export interface Position {
  latitude: number
  longitude: number
}

// Where the map starts when nothing has been chosen: London
export const DEFAULT_CENTER: Position = { latitude: 51.5074, longitude: -0.1278 }

export function emptyPickedLocation(): PickedLocation {
  return { name: '', address: '', url: '', latitude: null, longitude: null, timezone: null }
}

// A session's or the location table's location, to start editing from
export function pickedFrom(location: SessionLocation | LocationPreset): PickedLocation {
  return {
    name: location.name,
    address: location.address,
    url: location.url ?? '',
    latitude: location.latitude,
    longitude: location.longitude,
    timezone: location.latitude !== null && location.longitude !== null ? location.timezone : null
  }
}

export function positionOf(location: { latitude: number | null; longitude: number | null }): Position | null {
  return location.latitude !== null && location.longitude !== null
    ? { latitude: location.latitude, longitude: location.longitude }
    : null
}

// Why the location cannot be saved yet, or null if it can. The server checks
// the rest (lengths, the link) and says what is wrong.
export function pickedLocationError(picked: PickedLocation): string | null {
  if (picked.latitude === null || picked.longitude === null || picked.timezone === null) {
    return 'Find the location, or click the map to place the pin'
  }
  if (!picked.name.trim()) {
    return 'The location needs a name'
  }
  return null
}

// The location as sent to the server; only once pickedLocationError is null
export function toNewSessionLocation(picked: PickedLocation): NewSessionLocation {
  if (pickedLocationError(picked) !== null) {
    throw new Error('The location is not complete')
  }
  return {
    name: picked.name.trim(),
    address: picked.address.trim() || null,
    url: picked.url.trim() || null,
    latitude: picked.latitude!,
    longitude: picked.longitude!,
    timezone: picked.timezone!
  }
}

// The time zone at a position, from boundary data loaded only when first
// needed. Accurate to a few kilometres at a border.
export async function timezoneAt(position: Position): Promise<string> {
  const { default: tzLookup } = await import('@photostructure/tz-lookup')
  return tzLookup(position.latitude, position.longitude)
}
