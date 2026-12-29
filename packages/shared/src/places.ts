// Finding places, for choosing where a session is held (backend
// src/places.rs). The server asks OpenStreetMap's Nominatim, whose usage
// policy forbids searching as the user types: search only when asked to,
// e.g. by a button. Admins and trainers only.
import { apiRequest } from './api'
import type { Place } from './types'

// Places whose names match the text, best first. Rejects with an ApiError:
// 503 when the search is unavailable
export async function searchPlaces(text: string): Promise<Place[]> {
  return apiRequest<Place[]>('/places/search', { query: { q: text } })
}

// The place at a point, or null if there is nothing there to name
export async function findPlaceAt(latitude: number, longitude: number): Promise<Place | null> {
  return apiRequest<Place | null>('/places/reverse', { query: { lat: latitude, lon: longitude } })
}

// OpenStreetMap's page for a point, with a marker on it
export function openStreetMapUrl(latitude: number, longitude: number): string {
  const lat = latitude.toFixed(5)
  const lon = longitude.toFixed(5)
  return `https://www.openstreetmap.org/?mlat=${lat}&mlon=${lon}#map=17/${lat}/${lon}`
}
