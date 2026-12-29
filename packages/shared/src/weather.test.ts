import { describe, expect, it } from 'vitest'
import type { Forecast, Session, SessionLocation } from './types'
import { displayTemperature, forecastPeriodAt, sessionPlace, weatherSymbol } from './weather'

function period(start: string, hours: number, symbol_code: string) {
  return { start, hours, symbol_code, air_temperature: 7.4, wind_speed: 3, precipitation_amount: 0 }
}

const FORECAST: Forecast = {
  updated_at: '2026-12-15T09:00:00Z',
  fetched_at: '2026-12-15T10:05:00Z',
  periods: [
    period('2026-12-15T10:00:00Z', 1, 'cloudy'),
    period('2026-12-15T11:00:00Z', 1, 'fair_day'),
    period('2026-12-15T12:00:00Z', 6, 'rain')
  ]
}

describe('forecastPeriodAt', () => {
  it('finds the period a time falls in', () => {
    expect(forecastPeriodAt(FORECAST, '2026-12-15T10:00:00Z')?.symbol_code).toBe('cloudy')
    expect(forecastPeriodAt(FORECAST, '2026-12-15T10:59:00Z')?.symbol_code).toBe('cloudy')
    expect(forecastPeriodAt(FORECAST, new Date('2026-12-15T11:30:00Z'))?.symbol_code).toBe('fair_day')
    expect(forecastPeriodAt(FORECAST, '2026-12-15T17:59:00Z')?.symbol_code).toBe('rain')
  })

  it('gives null outside the forecast', () => {
    expect(forecastPeriodAt(FORECAST, '2026-12-15T09:59:00Z')).toBeNull()
    expect(forecastPeriodAt(FORECAST, '2026-12-15T18:00:00Z')).toBeNull()
  })
})

describe('weatherSymbol', () => {
  it('distinguishes day and night', () => {
    expect(weatherSymbol('clearsky_day')).toEqual({ icon: 'bi-sun', label: 'Clear sky' })
    expect(weatherSymbol('clearsky_night')).toEqual({ icon: 'bi-moon-stars', label: 'Clear sky' })
    expect(weatherSymbol('partlycloudy_polartwilight').icon).toBe('bi-cloud-moon')
    expect(weatherSymbol('partlycloudy_day').icon).toBe('bi-cloud-sun')
  })

  it('describes precipitation', () => {
    expect(weatherSymbol('lightrain')).toEqual({ icon: 'bi-cloud-drizzle', label: 'Light rain' })
    expect(weatherSymbol('rainshowers_day')).toEqual({ icon: 'bi-cloud-rain', label: 'Rain showers' })
    expect(weatherSymbol('heavyrain')).toEqual({ icon: 'bi-cloud-rain-heavy', label: 'Heavy rain' })
    expect(weatherSymbol('sleet')).toEqual({ icon: 'bi-cloud-sleet', label: 'Sleet' })
    expect(weatherSymbol('heavysnowshowers_night')).toEqual({ icon: 'bi-cloud-snow', label: 'Heavy snow showers' })
    expect(weatherSymbol('lightrainshowersandthunder_day')).toEqual({ icon: 'bi-cloud-lightning-rain', label: 'Light rain showers and thunder' })
  })

  it('covers the other symbols', () => {
    expect(weatherSymbol('cloudy')).toEqual({ icon: 'bi-clouds', label: 'Cloudy' })
    expect(weatherSymbol('fog')).toEqual({ icon: 'bi-cloud-fog2', label: 'Fog' })
    expect(weatherSymbol('fair_day')).toEqual({ icon: 'bi-sun', label: 'Fair' })
    expect(weatherSymbol('somethingnew')).toEqual({ icon: 'bi-cloud', label: 'somethingnew' })
  })
})

describe('displayTemperature', () => {
  it('rounds to a whole degree', () => {
    expect(displayTemperature(7.4)).toBe('7°C')
    expect(displayTemperature(7.5)).toBe('8°C')
    expect(displayTemperature(-0.4)).toBe('0°C')
    expect(displayTemperature(-3.6)).toBe('-4°C')
  })
})

describe('sessionPlace', () => {
  const location: SessionLocation = {
    id: 1, name: 'Oak Hill Park', address: '', url: null, latitude: 51.6384, longitude: -0.1561, timezone: 'Europe/London'
  }
  const at = (location: SessionLocation | null) => sessionPlace({ location } as Session)

  it('is the same for the same coordinates, to four decimal places', () => {
    expect(at(location)).toBe('51.6384,-0.1561')
    expect(at({ ...location, id: null, name: 'Elsewhere', latitude: 51.63841 })).toBe('51.6384,-0.1561')
    expect(at({ ...location, latitude: 51.6385 })).not.toBe(at(location))
  })

  it('is null without coordinates', () => {
    expect(at(null)).toBeNull()
    expect(at({ ...location, latitude: null, longitude: null })).toBeNull()
  })
})
