import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

server_dir = Path(__file__).resolve().parents[1] / 'server'
if not all((server_dir / name).is_file() for name in ('phones.py', 'nodes.py', 'fleet.py')):
    raise unittest.SkipTest('Server sources are missing')
sys.path.insert(0, str(server_dir))
import phones


class Everyday(unittest.TestCase):
    def test_names_follow_ids(self):
        app = SimpleNamespace(_load_json=lambda _: {'b': 'Phone'})
        names = phones.Phones(app, ValueError)
        rows = [dict(id='b', name='Tablet', kind='phone'), dict(id='a', name='Phone', kind='phone')]
        result = names.named(dict(devices=rows))
        self.assertEqual([r['name'] for r in result['devices']], ['Phone (2)', 'Phone'])
        self.assertEqual(result['devices'][0]['given'], 'Phone')

    def test_devices_use_current_computer_names_and_keep_the_editable_name(self):
        app = SimpleNamespace(_load_json=lambda _: {}, fleet=SimpleNamespace(machines={'desk': {'label': 'Work'}}))
        rows = [dict(id='a', kind='phone', name='Work'), dict(id='b', kind='computer', machine='desk', name='Old'),
                dict(id='c', kind='computer', name='work')]
        result = phones.Phones(app, ValueError).named(dict(devices=rows))['devices']
        self.assertEqual([r['name'] for r in result], ['Work (3)', 'Work', 'work (2)'])
        self.assertEqual(result[0]['given'], 'Work')
        self.assertEqual(rows[1]['name'], 'Old')

    def test_manual_kind_survives_poll(self):
        import fleet
        f = fleet.Fleet([dict(name='desk', label='Desk', target='node:desk')])
        f.set_form('desk', 'mini')
        f.learn('desk', {'device': {'form': 'desktop'}})
        self.assertEqual(f.config()[0]['form'], 'mini')
        f.set_form('desk', 'auto')
        f.learn('desk', {'device': {'form': 'server'}})
        self.assertEqual(f.config()[0]['form'], 'server')
        f.learn('desk', {'device': {}})
        self.assertIsNone(f.config()[0].get('form'))

    def test_phone_rename_persists_for_the_same_id(self):
        from threading import Lock
        from unittest.mock import patch
        state = {}
        app = SimpleNamespace(_load_json=lambda _: dict(state), _save_json=lambda _, d: state.update(d), prefs_lock=Lock())
        names = phones.Phones(app, ValueError)
        device = dict(id='abcdefgh', kind='phone', name='Tablet')
        with patch.object(phones.nodes_mod, 'devices', return_value=dict(devices=[device])), \
                patch.object(phones.nodes_mod, 'device_rename'):
            names.rename(dict(rename=device['id'], name='Study'))
            self.assertEqual(names.listed(), {'abcdefgh': 'Study'})
            # The roster disappears, then a new pairing supplies the original
            # device name. Only the returning identity gets its saved name.
            with patch.object(phones.nodes_mod, 'devices', return_value=dict(devices=[])):
                self.assertIsNone(names.listed())
            replacement = dict(device, id='ijklmnop')
            with patch.object(phones.nodes_mod, 'devices', return_value=dict(devices=[replacement, device])):
                self.assertEqual(names.listed(), {'abcdefgh': 'Study', 'ijklmnop': 'Tablet'})
            with self.assertRaises(ValueError):
                names.rename(dict(rename='ijklmnop', name='Study'))

    def test_phone_rename_updates_push_devices_and_survives_offline_node(self):
        from threading import Lock
        from unittest.mock import patch
        store = {
            'phone-names.json': {},
            'devices.json': {'tok1': {'device': 'abcdefgh', 'name': 'Tablet', 'added': 100.0}},
            'widget_tokens.json': {'wtok1': {'device': 'abcdefgh', 'name': 'Tablet', 'added': 90.0}},
        }
        app = SimpleNamespace(
            _load_json=lambda fn: {k: dict(v) if isinstance(v, dict) else v for k, v in store.get(fn, {}).items()},
            _save_json=lambda fn, d: store.__setitem__(fn, d),
            prefs_lock=Lock(),
            devices_lock=Lock(),
        )
        p = phones.Phones(app, ValueError)
        device = dict(id='abcdefgh', kind='phone', name='Tablet')
        with patch.object(phones.nodes_mod, 'devices', return_value=dict(devices=[device])), \
                patch.object(phones.nodes_mod, 'device_rename', return_value={'ok': True}) as rename_node:
            p.rename(dict(rename='abcdefgh', name='Pocket'))
        rename_node.assert_called_once_with('abcdefgh', 'Pocket')
        self.assertEqual(store['devices.json']['tok1']['name'], 'Pocket')
        self.assertEqual(store['widget_tokens.json']['wtok1']['name'], 'Pocket')
        # An older or offline node that rejects /devices/rename never breaks renaming
        with patch.object(phones.nodes_mod, 'devices', return_value=dict(devices=[device])), \
                patch.object(phones.nodes_mod, 'device_rename', side_effect=OSError('404')):
            p.rename(dict(rename='abcdefgh', name='Pocket 2'))
        self.assertEqual(store['phone-names.json']['abcdefgh'], 'Pocket 2')
        # Even when the node is offline, push device view still shows the new name
        with patch.object(phones.nodes_mod, 'devices', side_effect=OSError('offline')):
            view = p.view()
        self.assertEqual([d['name'] for d in view['devices']], ['Pocket 2', 'Pocket 2'])

    def test_undo_wont_overwrite_a_later_rename(self):
        import fleet
        f = fleet.Fleet([dict(name='desk', label='Desk', target='node:desk')])
        f.rename('desk', 'Work')
        f.restore_label('desk', 'Work', 'Desk')
        f.rename('desk', 'Study')
        with self.assertRaises(fleet.FleetError):
            f.restore_label('desk', 'Work', 'Desk')
        self.assertEqual(f.config()[0]['label'], 'Study')
