// The member picker's datalist: empty until two characters are typed, then
// the first twenty members whose name or email contains the typed text.
import { afterEach, describe, expect, it } from 'vitest'
import { mount, type VueWrapper } from '@vue/test-utils'
import type { UserSummary } from '@pfnext/shared'
import MemberPicker from './MemberPicker.vue'

const MEMBERS: UserSummary[] = [
  ...Array.from({ length: 25 }, (_, i) => ({ id: i + 1, name: `Runner ${i + 1}`, email: `runner${i + 1}@example.com` })),
  { id: 100, name: 'Alice', email: 'alice@example.com' }
] as UserSummary[]

let wrapper: VueWrapper

async function typed(text: string): Promise<string[]> {
  wrapper = mount(MemberPicker, { props: { members: MEMBERS, modelValue: null } })
  await wrapper.find('input').setValue(text)
  return wrapper.findAll('datalist option').map((o) => o.attributes('value')!)
}

afterEach(() => {
  wrapper?.unmount()
})

describe('MemberPicker', () => {
  it('offers nothing before two characters are typed', async () => {
    expect(await typed('a')).toEqual([])
  })

  it('offers members whose name or email contains the text, ignoring case', async () => {
    expect(await typed('ALI')).toEqual(['Alice <alice@example.com>'])
  })

  it('offers at most twenty members', async () => {
    const options = await typed('runner')
    expect(options).toHaveLength(20)
    expect(options[0]).toBe('Runner 1 <runner1@example.com>')
  })

  it('still selects a member typed in full', async () => {
    await typed('Alice <alice@example.com>')
    expect(wrapper.emitted('update:modelValue')).toEqual([[MEMBERS[25]]])
  })
})
