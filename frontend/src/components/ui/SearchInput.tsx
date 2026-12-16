import { forwardRef } from 'react';
import { Search } from 'lucide-react';

export const SearchInput = forwardRef<HTMLInputElement, {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  label?: string;
  placement?: 'pane' | 'content';
}>(function SearchInput({
  value,
  onChange,
  placeholder,
  label = placeholder,
  placement = 'pane',
}, ref) {
  return (
    <label className={`search-input${placement === 'content' ? ' search-input-content' : ''}`}>
      <Search size={16} />
      <input ref={ref} value={value} onChange={(event) => onChange(event.target.value)} placeholder={placeholder} aria-label={label} />
    </label>
  );
});
